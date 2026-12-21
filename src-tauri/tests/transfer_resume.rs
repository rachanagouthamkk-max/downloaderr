//! Transfer-level tests: resume after restart, remote changes, servers that
//! can't resume, expired download URLs and stop signals.

mod support;

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use tokio::sync::watch;

use downloaderr_lib::engine::limiter::SpeedLimiter;
use downloaderr_lib::engine::transfer::{
    run_transfer, FileProgress, SourceResolver, StopReason, TransferJob, TransferOutcome,
};
use downloaderr_lib::providers::{DownloadSource, ProviderError};
use support::*;

struct Resolver {
    url: String,
    refreshed_url: Option<String>,
    size: u64,
    version: String,
    range: bool,
    calls: AtomicUsize,
}

#[async_trait]
impl SourceResolver for Resolver {
    async fn resolve(&self, refresh: bool) -> Result<DownloadSource, ProviderError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let url = match (&self.refreshed_url, refresh) {
            (Some(u), true) => u.clone(),
            _ => self.url.clone(),
        };
        Ok(DownloadSource {
            url,
            headers: vec![],
            size: Some(self.size),
            version: Some(self.version.clone()),
            supports_range: self.range,
        })
    }
}

fn job(dir: &PathBuf, size: u64, known_version: Option<&str>) -> TransferJob {
    TransferJob {
        part_path: dir.join("clip.MOV.downloaderr-part"),
        final_path: dir.join("clip.MOV"),
        expected_size: Some(size),
        checksum: None,
        known_version: known_version.map(|s| s.to_string()),
        restart_approved: false,
        replace_existing: false,
        allow_silent_restart: false,
    }
}

async fn run(resolver: &Resolver, job: &TransferJob) -> TransferOutcome {
    let http = downloaderr_lib::build_http_client().unwrap();
    let progress = FileProgress::new(0, job.expected_size);
    let limiter = SpeedLimiter::new(0);
    let (_tx, mut rx) = watch::channel::<Option<StopReason>>(None);
    run_transfer(&http, resolver, job, &progress, &limiter, &mut rx).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resumes_from_bytes_on_disk_after_restart() {
    let tmp = TempDir::new("restart");
    let data = pattern(500_000, 40);
    let server = TestServer::start().await;
    server.serve("/f", Served::fast(data.clone()));
    let j = job(&tmp.path, data.len() as u64, Some("v1"));
    // Simulate a previous session that wrote the first 123,456 bytes.
    std::fs::write(&j.part_path, &data[..123_456]).unwrap();
    let r = Resolver {
        url: server.url("/f"),
        refreshed_url: None,
        size: data.len() as u64,
        version: "v1".into(),
        range: true,
        calls: AtomicUsize::new(0),
    };
    let out = run(&r, &j).await;
    assert!(matches!(out, TransferOutcome::Completed { .. }), "{out:?}");
    assert_eq!(std::fs::read(&j.final_path).unwrap(), data);
    let hits = server.hits_for("/f");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].range.as_deref(), Some("bytes=123456-"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_change_requires_permission_before_resuming() {
    let tmp = TempDir::new("changed");
    let data = pattern(200_000, 41);
    let server = TestServer::start().await;
    server.serve("/f", Served::fast(data.clone()));
    let j = job(&tmp.path, data.len() as u64, Some("v1"));
    std::fs::write(&j.part_path, &data[..1000]).unwrap();
    let r = Resolver {
        url: server.url("/f"),
        refreshed_url: None,
        size: data.len() as u64,
        version: "v2".into(),
        range: true,
        calls: AtomicUsize::new(0),
    };
    let out = run(&r, &j).await;
    assert!(matches!(out, TransferOutcome::NeedsPermission(_)), "{out:?}");
    assert_eq!(std::fs::metadata(&j.part_path).unwrap().len(), 1000, "partial kept");
    assert!(server.hits_for("/f").is_empty(), "nothing downloaded");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn never_silently_restarts_when_server_ignores_range() {
    let tmp = TempDir::new("norange");
    let data = pattern(300_000, 42);
    let server = TestServer::start().await;
    let mut served = Served::fast(data.clone());
    served.ignore_range = true;
    server.serve("/f", served);
    let j = job(&tmp.path, data.len() as u64, Some("v1"));
    std::fs::write(&j.part_path, &data[..5000]).unwrap();
    let r = Resolver {
        url: server.url("/f"),
        refreshed_url: None,
        size: data.len() as u64,
        version: "v1".into(),
        range: true,
        calls: AtomicUsize::new(0),
    };
    let out = run(&r, &j).await;
    assert!(matches!(out, TransferOutcome::NeedsPermission(_)), "{out:?}");
    assert_eq!(std::fs::metadata(&j.part_path).unwrap().len(), 5000, "partial untouched");

    // With permission it restarts from zero and completes.
    let mut approved = j.clone();
    approved.restart_approved = true;
    let out = run(&r, &approved).await;
    assert!(matches!(out, TransferOutcome::Completed { .. }), "{out:?}");
    assert_eq!(std::fs::read(&j.final_path).unwrap(), data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refreshes_expired_download_urls() {
    let tmp = TempDir::new("expired");
    let data = pattern(100_000, 43);
    let server = TestServer::start().await;
    let mut expired = Served::fast(vec![]);
    expired.status_once = Some(401);
    server.serve("/expired", expired);
    server.serve("/fresh", Served::fast(data.clone()));
    let j = job(&tmp.path, data.len() as u64, None);
    let r = Resolver {
        url: server.url("/expired"),
        refreshed_url: Some(server.url("/fresh")),
        size: data.len() as u64,
        version: "v1".into(),
        range: true,
        calls: AtomicUsize::new(0),
    };
    let out = run(&r, &j).await;
    assert!(matches!(out, TransferOutcome::Completed { .. }), "{out:?}");
    assert_eq!(r.calls.load(Ordering::SeqCst), 2, "resolved once more with refresh");
    assert_eq!(std::fs::read(&j.final_path).unwrap(), data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expired_authentication_is_reported() {
    let tmp = TempDir::new("auth");
    let server = TestServer::start().await;
    let mut s = Served::fast(vec![1, 2, 3]);
    s.status_once = Some(401);
    server.serve("/a", s.clone());
    server.serve("/b", s);
    let j = job(&tmp.path, 3, None);
    let r = Resolver {
        url: server.url("/a"),
        refreshed_url: Some(server.url("/b")),
        size: 3,
        version: "v1".into(),
        range: true,
        calls: AtomicUsize::new(0),
    };
    let out = run(&r, &j).await;
    assert_eq!(out, TransferOutcome::AuthRequired);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_signal_pauses_and_keeps_partial() {
    let tmp = TempDir::new("stop");
    let data = pattern(4 * 1024 * 1024, 44);
    let server = TestServer::start().await;
    server.serve("/f", Served::slow(data.clone()));
    let j = job(&tmp.path, data.len() as u64, None);
    let r = Arc::new(Resolver {
        url: server.url("/f"),
        refreshed_url: None,
        size: data.len() as u64,
        version: "v1".into(),
        range: true,
        calls: AtomicUsize::new(0),
    });
    let (tx, mut rx) = watch::channel::<Option<StopReason>>(None);
    let part = j.part_path.clone();
    let r2 = r.clone();
    let j2 = j.clone();
    let task = tokio::spawn(async move {
        let http = downloaderr_lib::build_http_client().unwrap();
        let progress = FileProgress::new(0, j2.expected_size);
        let limiter = SpeedLimiter::new(0);
        run_transfer(&http, r2.as_ref(), &j2, &progress, &limiter, &mut rx).await
    });
    wait_until("partial written", std::time::Duration::from_secs(10), || file_len(&part) > 32 * 1024).await;
    tx.send(Some(StopReason::Pause)).unwrap();
    let out = task.await.unwrap();
    assert_eq!(out, TransferOutcome::Stopped(StopReason::Pause));
    let len = file_len(&part);
    assert!(len > 0 && len < data.len() as u64);
    assert!(!j.final_path.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn short_body_is_retryable_not_complete() {
    let tmp = TempDir::new("short");
    let data = pattern(200_000, 45);
    let server = TestServer::start().await;
    let mut s = Served::fast(data.clone());
    s.drop_after = Some(50_000);
    server.serve("/f", s);
    let j = job(&tmp.path, data.len() as u64, None);
    let r = Resolver {
        url: server.url("/f"),
        refreshed_url: None,
        size: data.len() as u64,
        version: "v1".into(),
        range: true,
        calls: AtomicUsize::new(0),
    };
    let out = run(&r, &j).await;
    assert!(matches!(out, TransferOutcome::Retryable { network: true, .. }), "{out:?}");
    assert!(!j.final_path.exists());
    let out = run(&r, &j).await;
    assert!(matches!(out, TransferOutcome::Completed { .. }), "{out:?}");
    assert_eq!(std::fs::read(&j.final_path).unwrap(), data);
}
