//! Streams one file to disk with resume support.
//!
//! * Bytes go straight from the network to a `.downloaderr-part` file; files
//!   are never held in memory.
//! * Resuming uses HTTP `Range` requests; the server must answer with a
//!   matching `Content-Range`, otherwise the partial data is kept and the user
//!   is asked before anything restarts from zero.
//! * Before resuming, the remote version (Drive revision / Graph cTag) and
//!   size are compared with what was recorded when the download began.
//! * Finished files are size-checked, checksum-verified when the provider
//!   supplies a hash, then atomically renamed into place.

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::Client;
use tokio::io::AsyncWriteExt;
use tokio::sync::watch;

use super::checksum;
use super::limiter::SpeedLimiter;
use crate::domain::fsutil;
use crate::domain::http::{classify_forbidden, parse_content_range, parse_retry_after, Forbidden};
use crate::model::Checksum;
use crate::providers::{DownloadSource, ProviderError};

/// A stalled connection (no bytes for this long) is treated as dropped.
const STALL_TIMEOUT: Duration = Duration::from_secs(60);
/// Below this size a file may restart from zero without asking.
pub const SILENT_RESTART_LIMIT: u64 = 32 * 1024 * 1024;

pub const MSG_RESUME_UNSUPPORTED: &str =
    "The provider can't resume this file. Restart it from the beginning? The partial data will be replaced.";
pub const MSG_REMOTE_CHANGED: &str =
    "This file changed in the cloud after the download started. Restart it from the beginning?";
pub const MSG_PART_TOO_LARGE: &str =
    "The partial file on disk is larger than the cloud file. Restart it from the beginning?";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    Pause,
    Cancel,
}

/// Live progress shared between a transfer and the progress reporter.
pub struct FileProgress {
    downloaded: AtomicU64,
    /// u64::MAX means unknown.
    total: AtomicU64,
    verifying: AtomicBool,
    observed: Mutex<Option<(Option<String>, Option<u64>)>>,
}

impl FileProgress {
    pub fn new(downloaded: u64, total: Option<u64>) -> Self {
        FileProgress {
            downloaded: AtomicU64::new(downloaded),
            total: AtomicU64::new(total.unwrap_or(u64::MAX)),
            verifying: AtomicBool::new(false),
            observed: Mutex::new(None),
        }
    }

    pub fn downloaded(&self) -> u64 {
        self.downloaded.load(Ordering::Relaxed)
    }

    pub fn set_downloaded(&self, v: u64) {
        self.downloaded.store(v, Ordering::Relaxed);
    }

    pub fn total(&self) -> Option<u64> {
        match self.total.load(Ordering::Relaxed) {
            u64::MAX => None,
            v => Some(v),
        }
    }

    pub fn set_total(&self, v: u64) {
        self.total.store(v, Ordering::Relaxed);
    }

    pub fn verifying(&self) -> bool {
        self.verifying.load(Ordering::Relaxed)
    }

    fn set_verifying(&self, v: bool) {
        self.verifying.store(v, Ordering::Relaxed);
    }

    /// Remote (version, size) seen when this transfer started.
    pub fn observed(&self) -> Option<(Option<String>, Option<u64>)> {
        self.observed.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set_observed(&self, version: Option<String>, size: Option<u64>) {
        *self.observed.lock().unwrap_or_else(|e| e.into_inner()) = Some((version, size));
    }
}

#[derive(Debug, Clone)]
pub struct TransferJob {
    pub part_path: PathBuf,
    pub final_path: PathBuf,
    pub expected_size: Option<u64>,
    pub checksum: Option<Checksum>,
    /// Version recorded when the download first started.
    pub known_version: Option<String>,
    /// The user allowed a restart from zero.
    pub restart_approved: bool,
    /// The user chose "Replace" for existing files.
    pub replace_existing: bool,
    /// Small files and exports may restart from zero without asking.
    pub allow_silent_restart: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferOutcome {
    Completed { final_path: PathBuf, bytes: u64 },
    /// Paused or cancelled; partial data is untouched.
    Stopped(StopReason),
    NeedsPermission(String),
    Retryable {
        message: String,
        retry_after: Option<Duration>,
        /// Looks like a connectivity problem rather than a provider error.
        network: bool,
    },
    Failed(String),
    ChecksumMismatch,
    AuthRequired,
    StorageFull,
    DriveMissing,
}

/// Fetches a fresh download URL (and refreshed credentials) for a file.
#[async_trait]
pub trait SourceResolver: Send + Sync {
    async fn resolve(&self, refresh: bool) -> Result<DownloadSource, ProviderError>;
}

fn current_stop(stop: &watch::Receiver<Option<StopReason>>) -> Option<StopReason> {
    *stop.borrow()
}

/// Resolves when a stop is requested (or the engine dropped the handle).
pub async fn wait_stop(stop: &mut watch::Receiver<Option<StopReason>>) -> StopReason {
    loop {
        if let Some(r) = current_stop(stop) {
            return r;
        }
        if stop.changed().await.is_err() {
            return StopReason::Pause;
        }
    }
}

#[cfg(windows)]
const DISK_FULL: &[i32] = &[39, 112];
#[cfg(not(windows))]
const DISK_FULL: &[i32] = &[28, 69, 122];

#[cfg(windows)]
const DEVICE_GONE: &[i32] = &[2, 3, 15, 21, 55, 433, 1006, 1167];
#[cfg(not(windows))]
const DEVICE_GONE: &[i32] = &[2, 5, 6, 19];

pub fn outcome_from_io(e: &io::Error) -> TransferOutcome {
    match e.raw_os_error() {
        Some(code) if DISK_FULL.contains(&code) => TransferOutcome::StorageFull,
        Some(code) if DEVICE_GONE.contains(&code) => TransferOutcome::DriveMissing,
        _ => TransferOutcome::Retryable {
            message: format!("Couldn't write to the destination drive ({e})."),
            retry_after: None,
            network: false,
        },
    }
}

fn network_outcome(e: &reqwest::Error) -> TransferOutcome {
    TransferOutcome::Retryable {
        message: if e.is_timeout() {
            "The connection timed out.".into()
        } else {
            "The connection was lost.".into()
        },
        retry_after: None,
        network: true,
    }
}

pub fn outcome_from_provider(e: ProviderError) -> TransferOutcome {
    match e {
        ProviderError::AuthRequired => TransferOutcome::AuthRequired,
        ProviderError::AccessDenied(m) => TransferOutcome::Failed(m),
        ProviderError::NotFound => {
            TransferOutcome::Failed("This file is no longer available in the cloud, or access was removed.".into())
        }
        ProviderError::RateLimited { retry_after } => TransferOutcome::Retryable {
            message: "The provider is limiting requests.".into(),
            retry_after,
            network: false,
        },
        ProviderError::QuotaExceeded(m) => TransferOutcome::Failed(m),
        ProviderError::Unavailable(_) => TransferOutcome::Retryable {
            message: "The provider is temporarily unavailable.".into(),
            retry_after: None,
            network: false,
        },
        ProviderError::Network(_) => TransferOutcome::Retryable {
            message: "The connection was lost.".into(),
            retry_after: None,
            network: true,
        },
        ProviderError::Invalid(m) => TransferOutcome::Failed(format!("Unexpected response from the provider: {m}")),
        ProviderError::NotConfigured(m) => TransferOutcome::Failed(m),
    }
}

async fn truncate_part(job: &TransferJob) -> Result<(), TransferOutcome> {
    match tokio::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(&job.part_path)
        .await
    {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(outcome_from_io(&e)),
    }
}

/// Downloads (or resumes) one file. Returns when finished, stopped, or when
/// an error needs the engine's attention.
pub async fn run_transfer(
    http: &Client,
    resolver: &dyn SourceResolver,
    job: &TransferJob,
    progress: &FileProgress,
    limiter: &SpeedLimiter,
    stop: &mut watch::Receiver<Option<StopReason>>,
) -> TransferOutcome {
    if let Some(r) = current_stop(stop) {
        return TransferOutcome::Stopped(r);
    }

    let mut source = tokio::select! {
        biased;
        r = wait_stop(stop) => return TransferOutcome::Stopped(r),
        s = resolver.resolve(false) => match s {
            Ok(s) => s,
            Err(e) => return outcome_from_provider(e),
        },
    };

    let mut offset = match tokio::fs::metadata(&job.part_path).await {
        Ok(m) => m.len(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
        Err(e) => return outcome_from_io(&e),
    };
    let may_restart = job.allow_silent_restart || job.restart_approved;

    // Has the cloud file changed since we started?
    let version_changed = matches!((&job.known_version, &source.version), (Some(a), Some(b)) if a != b);
    let size_changed = matches!((job.expected_size, source.size), (Some(a), Some(b)) if a != b);
    if (version_changed || size_changed) && offset > 0 {
        if may_restart {
            if let Err(o) = truncate_part(job).await {
                return o;
            }
            offset = 0;
        } else {
            return TransferOutcome::NeedsPermission(MSG_REMOTE_CHANGED.into());
        }
    }

    let mut expected = source.size.or(job.expected_size);
    progress.set_observed(source.version.clone(), source.size);
    if let Some(sz) = expected {
        progress.set_total(sz);
        if offset > sz {
            if may_restart {
                if let Err(o) = truncate_part(job).await {
                    return o;
                }
                offset = 0;
            } else {
                return TransferOutcome::NeedsPermission(MSG_PART_TOO_LARGE.into());
            }
        }
    }
    if offset > 0 && !source.supports_range {
        if may_restart {
            if let Err(o) = truncate_part(job).await {
                return o;
            }
            offset = 0;
        } else {
            return TransferOutcome::NeedsPermission(MSG_RESUME_UNSUPPORTED.into());
        }
    }
    progress.set_downloaded(offset);

    // A previous run may have finished the bytes but not the rename.
    let already_complete = matches!(expected, Some(sz) if sz > 0 && offset == sz);
    if !already_complete {
        let mut refreshed = false;
        loop {
            let mut rb = http.get(&source.url);
            for (k, v) in &source.headers {
                rb = rb.header(k.as_str(), v.as_str());
            }
            if offset > 0 {
                rb = rb.header(reqwest::header::RANGE, format!("bytes={offset}-"));
            }
            let resp = tokio::select! {
                biased;
                r = wait_stop(stop) => return TransferOutcome::Stopped(r),
                res = rb.send() => match res {
                    Ok(r) => r,
                    Err(e) => return network_outcome(&e),
                },
            };
            let status = resp.status().as_u16();
            match status {
                200 | 206 => {}
                401 | 403 | 410 if !refreshed => {
                    // Expired download URL or token: fetch a fresh one once.
                    refreshed = true;
                    match resolver.resolve(true).await {
                        Ok(s) => {
                            if matches!((&source.version, &s.version), (Some(a), Some(b)) if a != b) && offset > 0 && !may_restart {
                                return TransferOutcome::NeedsPermission(MSG_REMOTE_CHANGED.into());
                            }
                            source = s;
                            continue;
                        }
                        Err(e) => return outcome_from_provider(e),
                    }
                }
                401 => return TransferOutcome::AuthRequired,
                403 => {
                    let body = resp.text().await.unwrap_or_default();
                    return match classify_forbidden(&body) {
                        Forbidden::RateLimited => TransferOutcome::Retryable {
                            message: "The provider is limiting downloads.".into(),
                            retry_after: None,
                            network: false,
                        },
                        Forbidden::QuotaExceeded => TransferOutcome::Failed(
                            "The provider's download limit for this file has been reached. Try again later.".into(),
                        ),
                        Forbidden::DownloadDisabled => {
                            TransferOutcome::Failed("The owner has turned off downloading for this file.".into())
                        }
                        Forbidden::AccessDenied => {
                            TransferOutcome::Failed("Access to this file was denied by the provider.".into())
                        }
                    };
                }
                404 | 410 => {
                    return TransferOutcome::Failed("This file is no longer available in the cloud.".into())
                }
                416 => {
                    if expected == Some(offset) {
                        break;
                    }
                    if may_restart {
                        if let Err(o) = truncate_part(job).await {
                            return o;
                        }
                        offset = 0;
                        progress.set_downloaded(0);
                        continue;
                    }
                    return TransferOutcome::NeedsPermission(MSG_RESUME_UNSUPPORTED.into());
                }
                429 | 500..=599 => {
                    let ra = resp
                        .headers()
                        .get(reqwest::header::RETRY_AFTER)
                        .and_then(|v| v.to_str().ok())
                        .and_then(parse_retry_after);
                    return TransferOutcome::Retryable {
                        message: "The provider is temporarily unavailable.".into(),
                        retry_after: ra,
                        network: false,
                    };
                }
                other => {
                    return TransferOutcome::Failed(format!("Unexpected response from the provider (HTTP {other})."))
                }
            }

            let content_range = resp
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_content_range);
            let append = if status == 206 {
                match content_range {
                    Some((start, _, total)) if start == offset => {
                        if expected.is_none() {
                            if let Some(t) = total {
                                expected = Some(t);
                                progress.set_total(t);
                            }
                        }
                        true
                    }
                    _ => {
                        // The server answered a different range than asked.
                        if may_restart {
                            if let Err(o) = truncate_part(job).await {
                                return o;
                            }
                            offset = 0;
                            progress.set_downloaded(0);
                            continue;
                        }
                        return TransferOutcome::NeedsPermission(MSG_RESUME_UNSUPPORTED.into());
                    }
                }
            } else {
                // 200: full body. Only acceptable from zero (or if allowed).
                if offset > 0 {
                    if !may_restart {
                        return TransferOutcome::NeedsPermission(MSG_RESUME_UNSUPPORTED.into());
                    }
                    offset = 0;
                    progress.set_downloaded(0);
                }
                if expected.is_none() {
                    if let Some(len) = resp.content_length() {
                        expected = Some(len);
                        progress.set_total(len);
                    }
                }
                false
            };

            let file = match tokio::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .append(append)
                .truncate(!append)
                .open(&job.part_path)
                .await
            {
                Ok(f) => f,
                Err(e) => return outcome_from_io(&e),
            };
            let mut writer = tokio::io::BufWriter::with_capacity(1 << 20, file);
            let mut stream = Box::pin(resp.bytes_stream());
            loop {
                let next = tokio::select! {
                    biased;
                    r = wait_stop(stop) => {
                        let _ = writer.flush().await;
                        return TransferOutcome::Stopped(r);
                    }
                    n = tokio::time::timeout(STALL_TIMEOUT, stream.next()) => n,
                };
                match next {
                    Err(_) => {
                        let _ = writer.flush().await;
                        return TransferOutcome::Retryable {
                            message: "The connection stalled.".into(),
                            retry_after: None,
                            network: true,
                        };
                    }
                    Ok(None) => break,
                    Ok(Some(Err(e))) => {
                        let _ = writer.flush().await;
                        return network_outcome(&e);
                    }
                    Ok(Some(Ok(chunk))) => {
                        limiter.acquire(chunk.len() as u64).await;
                        if let Err(e) = writer.write_all(&chunk).await {
                            return outcome_from_io(&e);
                        }
                        offset += chunk.len() as u64;
                        progress.set_downloaded(offset);
                        if let Some(sz) = expected {
                            if offset > sz {
                                let _ = writer.flush().await;
                                return TransferOutcome::Failed(
                                    "The provider sent more data than expected.".into(),
                                );
                            }
                        }
                    }
                }
            }
            if let Err(e) = writer.flush().await {
                return outcome_from_io(&e);
            }
            let file = writer.into_inner();
            if let Err(e) = file.sync_all().await {
                return outcome_from_io(&e);
            }
            drop(file);
            break;
        }
    }

    if let Some(sz) = expected {
        if offset < sz {
            return TransferOutcome::Retryable {
                message: "The download ended early.".into(),
                retry_after: None,
                network: true,
            };
        }
    }

    // Verify against the provider checksum (on a blocking thread).
    if let Some(ck) = job.checksum.clone() {
        progress.set_verifying(true);
        let abort = Arc::new(AtomicBool::new(false));
        let abort2 = abort.clone();
        let path = job.part_path.clone();
        let mut handle = tokio::task::spawn_blocking(move || checksum::file_matches(&path, &ck, &abort2));
        let res = tokio::select! {
            r = &mut handle => r,
            s = wait_stop(stop) => {
                abort.store(true, Ordering::Relaxed);
                let _ = handle.await;
                progress.set_verifying(false);
                return TransferOutcome::Stopped(s);
            }
        };
        progress.set_verifying(false);
        match res {
            Ok(Ok(true)) => {}
            Ok(Ok(false)) => return TransferOutcome::ChecksumMismatch,
            Ok(Err(e)) => return outcome_from_io(&e),
            Err(_) => return TransferOutcome::Failed("Verification stopped unexpectedly.".into()),
        }
    }

    let part = job.part_path.clone();
    let fin = job.final_path.clone();
    let replace = job.replace_existing;
    match tokio::task::spawn_blocking(move || fsutil::finalize(&part, &fin, replace)).await {
        Ok(Ok(final_path)) => TransferOutcome::Completed {
            final_path,
            bytes: offset,
        },
        Ok(Err(e)) => outcome_from_io(&e),
        Err(_) => TransferOutcome::Failed("Couldn't move the finished file into place.".into()),
    }
}
