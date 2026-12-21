//! The download engine: owns the queue, runs transfers in the background,
//! applies priority/network/storage/drive rules and performs safe cleanup
//! when the user cancels.
//!
//! Concurrency model
//! * `State` sits behind a std `Mutex` that is only held for short,
//!   non-async sections.
//! * Every transfer runs in its own tokio task with a `watch` channel for
//!   pause/cancel. Cancellation waits for the transfer to finish (so its file
//!   handle is closed) before deleting anything.
//! * `reconcile` asks the pure scheduler which files should run and
//!   starts/stops transfers to match. It runs on every state change and once
//!   per second.

pub mod checksum;
pub mod limiter;
pub mod transfer;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::{watch, Notify};

use crate::auth::oauth::random_string;
use crate::auth::TokenSource;
use crate::db::Database;
use crate::domain::cleanup::{self, CleanupOutcome};
use crate::domain::fsutil::{self, NameRegistry};
use crate::domain::links;
use crate::domain::rate::{self, SpeedMeter, StorageProjection};
use crate::domain::scheduler::{self, Conditions, PlanFile, PlanTask};
use crate::domain::status::{FileStatus, ProviderKind, TaskStatus};
use crate::domain::volume::{relative_to_mount, simplify_path};
use crate::error::{AppError, AppResult};
use crate::events::{self, EventSink, FileProgressView, Level, ProgressEvent, TaskProgressView, Toast};
use crate::model::{now_millis, totals, ConflictPolicy, FileRec, TaskRec, TaskView};
use crate::network::{NetworkProbe, NetworkState};
use crate::providers::{with_retries, CloudProvider, Creds, DownloadSource, Page, ProviderError, RemoteItem, RemoteRef};
use crate::settings::Settings;
use crate::storage::{find_volume, VolumeInfo, VolumeProbe, CASE_INSENSITIVE_PATHS};
use limiter::SpeedLimiter;
use transfer::{FileProgress, SourceResolver, StopReason, TransferJob, TransferOutcome, SILENT_RESTART_LIMIT};

const SETTINGS_KEY: &str = "settings";
const MAX_SCAN_ITEMS: usize = 50_000;

pub struct EngineDeps {
    pub db: Arc<Database>,
    pub http: reqwest::Client,
    pub providers: Vec<Arc<dyn CloudProvider>>,
    pub tokens: Arc<dyn TokenSource>,
    pub sink: Arc<dyn EventSink>,
    pub volumes: Arc<dyn VolumeProbe>,
    pub network: Arc<dyn NetworkProbe>,
}

#[derive(Debug, Clone)]
pub struct EngineTimings {
    pub reconcile: Duration,
    pub progress: Duration,
    pub storage: Duration,
    pub network_online: Duration,
    pub network_offline: Duration,
    pub network_retry_delay: Duration,
}

impl Default for EngineTimings {
    fn default() -> Self {
        EngineTimings {
            reconcile: Duration::from_secs(1),
            progress: Duration::from_millis(250),
            storage: Duration::from_secs(3),
            network_online: Duration::from_secs(5),
            network_offline: Duration::from_secs(2),
            network_retry_delay: Duration::from_secs(2),
        }
    }
}

struct WorkerHandle {
    stop: watch::Sender<Option<StopReason>>,
    done: watch::Receiver<bool>,
}

struct LinkSession {
    provider: ProviderKind,
    account_id: Option<String>,
    root: RemoteItem,
    items: HashMap<String, RemoteItem>,
}

struct State {
    settings: Settings,
    order: Vec<i64>,
    tasks: HashMap<i64, TaskRec>,
    files: HashMap<i64, FileRec>,
    workers: HashMap<i64, WorkerHandle>,
    progress: HashMap<i64, Arc<FileProgress>>,
    meters: HashMap<i64, SpeedMeter>,
    network: NetworkState,
    volumes: Vec<VolumeInfo>,
    volumes_known: bool,
    missing_volumes: HashSet<String>,
    auth_notified: HashSet<i64>,
    completed_this_session: bool,
}

struct Inner {
    deps: EngineDeps,
    timings: EngineTimings,
    providers: HashMap<ProviderKind, Arc<dyn CloudProvider>>,
    state: Mutex<State>,
    wake: Notify,
    storage_wake: Notify,
    network_wake: Notify,
    reconcile_lock: tokio::sync::Mutex<()>,
    limiter: SpeedLimiter,
    sessions: Mutex<HashMap<String, LinkSession>>,
    started: AtomicBool,
}

#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
}

// ---- views & requests -------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub tasks: Vec<TaskView>,
    pub settings: Settings,
    pub network: NetworkState,
    pub volumes: Vec<VolumeInfo>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkAnalysis {
    pub session_id: String,
    pub provider: ProviderKind,
    pub root: RemoteItem,
    pub page: Option<Page>,
    pub account_email: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddTaskRequest {
    pub session_id: String,
    pub file_ids: Vec<String>,
    pub destination: String,
    pub conflict_policy: ConflictPolicy,
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictView {
    pub file_id: String,
    pub name: String,
    pub local_path: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageInfo {
    pub path: String,
    pub exists: bool,
    pub volume: Option<VolumeInfo>,
    pub projection: Option<StorageProjection>,
}

enum CleanupReport {
    Deleted,
    Nothing,
    Pending,
    Kept(String),
}

// ---- helpers ----------------------------------------------------------------

fn lock_state(m: &Mutex<State>) -> MutexGuard<'_, State> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

async fn wait_done(rx: &mut watch::Receiver<bool>) {
    loop {
        if *rx.borrow() {
            return;
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}

fn path_key(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    if CASE_INSENSITIVE_PATHS {
        s.to_lowercase()
    } else {
        s
    }
}

fn volume_present(st: &State, t: &TaskRec) -> bool {
    if t.volume_id.starts_with("path:") {
        return t.dest_root.exists();
    }
    if !st.volumes_known {
        return true;
    }
    st.volumes.iter().any(|v| v.id == t.volume_id)
}

fn task_view(st: &State, t: &TaskRec, now: Instant) -> TaskView {
    let files: Vec<&FileRec> = t.file_ids.iter().filter_map(|id| st.files.get(id)).collect();
    let tot = totals(files.iter().copied());
    TaskView {
        id: t.id,
        code: t.code.clone(),
        name: t.name.clone(),
        provider: t.provider,
        status: t.status,
        error: t.error.clone(),
        destination: t.dest_root.to_string_lossy().to_string(),
        volume_label: t.volume_label.clone(),
        created_at: t.created_at,
        completed_at: t.completed_at,
        total_bytes: tot.total_bytes,
        downloaded_bytes: tot.downloaded_bytes,
        size_known: tot.size_known,
        total_files: tot.total_files,
        completed_files: tot.completed_files,
        active_files: tot.active_files,
        failed_files: tot.failed_files,
        files: files.iter().map(|f| f.view(&t.dest_root, now)).collect(),
    }
}

fn conditions(st: &State) -> Conditions {
    let mut c = Conditions {
        network_online: st.network.online,
        offline_providers: st.network.offline_providers(),
        missing_volumes: st.missing_volumes.clone(),
        reserve_bytes: st.settings.reserve_bytes(),
        auto_resume: st.settings.auto_resume,
        ..Conditions::default()
    };
    for v in &st.volumes {
        c.free_bytes.insert(v.id.clone(), v.available);
    }
    c
}

/// Marks a task finished when none of its files can make progress any more.
fn finalize_task_locked(st: &mut State, task_id: i64) -> Option<(TaskRec, Vec<Toast>)> {
    let t = st.tasks.get(&task_id)?;
    if matches!(t.status, TaskStatus::Completed | TaskStatus::Cancelled) {
        return None;
    }
    let files: Vec<&FileRec> = t.file_ids.iter().filter_map(|id| st.files.get(id)).collect();
    if files.is_empty() || files.iter().any(|f| !f.status.is_terminal()) {
        return None;
    }
    let failed = files.iter().filter(|f| f.status == FileStatus::Failed).count();
    let any_completed = files.iter().any(|f| f.status == FileStatus::Completed);
    let all_skipped = files.iter().all(|f| f.status == FileStatus::Skipped);
    let new_status = if failed > 0 {
        TaskStatus::Failed
    } else if any_completed || all_skipped {
        TaskStatus::Completed
    } else {
        TaskStatus::Cancelled
    };
    if new_status == t.status {
        return None;
    }
    let code = t.code.clone();
    let name = t.name.clone();
    let t = st.tasks.get_mut(&task_id)?;
    t.status = new_status;
    let mut toasts = Vec::new();
    match new_status {
        TaskStatus::Failed => {
            t.error = Some(if failed == 1 {
                "1 file failed. You can retry it on its own.".to_string()
            } else {
                format!("{failed} files failed. You can retry them individually.")
            });
            toasts.push(
                Toast::new("download_failed", Level::Error, "Download failed", format!("{code} · {name}: {}", t.error.clone().unwrap_or_default()))
                    .native(),
            );
        }
        TaskStatus::Completed => {
            t.error = None;
            t.completed_at = Some(now_millis());
            toasts.push(
                Toast::new("task_completed", Level::Success, "Task completed", format!("{code} · {name} finished downloading."))
                    .native(),
            );
        }
        _ => {
            t.error = None;
            t.completed_at = Some(now_millis());
        }
    }
    let rec = t.clone();
    if new_status == TaskStatus::Completed {
        st.completed_this_session = true;
        let all_done = st.tasks.values().all(|t| t.status.is_terminal());
        if all_done {
            toasts.push(
                Toast::new("all_completed", Level::Success, "All downloads completed", "Everything in your queue has finished.")
                    .native(),
            );
        }
    }
    Some((rec, toasts))
}

/// Resolves download URLs for one file through its provider.
struct ProviderResolver {
    provider: Arc<dyn CloudProvider>,
    tokens: Arc<dyn TokenSource>,
    account: Option<String>,
    remote: RemoteRef,
}

#[async_trait]
impl SourceResolver for ProviderResolver {
    async fn resolve(&self, refresh: bool) -> Result<DownloadSource, ProviderError> {
        let creds = match &self.account {
            Some(a) => Creds::bearer(self.tokens.access_token(a, refresh).await?),
            None => Creds::default(),
        };
        self.provider.download_source(&self.remote, &creds).await
    }
}

struct FileJobInfo {
    provider: ProviderKind,
    account: Option<String>,
    dest_root: PathBuf,
    local_rel: PathBuf,
    remote: RemoteRef,
    size: Option<u64>,
    checksum: Option<crate::model::Checksum>,
    version: Option<String>,
    restart_approved: bool,
    replace: bool,
    is_export: bool,
    present: bool,
}

/// Validates a destination chosen by the user and returns its canonical form.
pub fn validate_destination(dest: &str) -> AppResult<PathBuf> {
    let trimmed = dest.trim();
    let p = PathBuf::from(trimmed);
    if trimmed.is_empty() || !p.is_absolute() {
        return Err(AppError::new("destination", "Choose a download folder."));
    }
    let meta = std::fs::metadata(&p).map_err(|_| {
        AppError::new("destination", "The download folder doesn't exist or its drive isn't connected.")
    })?;
    if !meta.is_dir() {
        return Err(AppError::new("destination", "The download destination must be a folder."));
    }
    let canon = simplify_path(&p.canonicalize()?);
    let probe = canon.join(format!(".downloaderr-write-test-{}", random_string(10)));
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(f) => {
            drop(f);
            let _ = std::fs::remove_file(&probe);
        }
        Err(_) => {
            return Err(AppError::new(
                "destination",
                "Downloaderr can't write to this folder. Choose another folder or check its permissions.",
            ))
        }
    }
    Ok(canon)
}

/// Unique, safe relative paths for the selected cloud items.
pub fn plan_paths(items: &[RemoteItem]) -> Vec<PathBuf> {
    let mut reg = NameRegistry::new();
    items
        .iter()
        .map(|it| {
            let folders: Vec<&str> = it.path.iter().map(|s| s.as_str()).collect();
            reg.claim(&fsutil::safe_relative_path(&folders, &it.name))
        })
        .collect()
}

impl Engine {
    pub fn new(deps: EngineDeps, timings: EngineTimings) -> AppResult<Engine> {
        let settings = match deps.db.get_setting(SETTINGS_KEY)? {
            Some(json) => serde_json::from_str::<Settings>(&json).unwrap_or_default().sanitized(),
            None => Settings::default(),
        };

        let mut order = Vec::new();
        let mut tasks = HashMap::new();
        for t in deps.db.load_tasks()? {
            order.push(t.id);
            tasks.insert(t.id, t);
        }
        let mut files = HashMap::new();
        for f in deps.db.load_files()? {
            if let Some(t) = tasks.get_mut(&f.task_id) {
                t.file_ids.push(f.id);
            }
            files.insert(f.id, f);
        }

        // Restore: nothing is "downloading" after a restart.
        let mut changed_tasks = Vec::new();
        for t in tasks.values_mut() {
            if t.status.is_terminal() {
                continue;
            }
            let new = if !settings.restore_queue {
                TaskStatus::PausedManual
            } else if t.status == TaskStatus::Downloading {
                TaskStatus::Queued
            } else {
                t.status
            };
            if new != t.status {
                t.status = new;
                changed_tasks.push(t.clone());
            }
        }
        let mut changed_files = Vec::new();
        for f in files.values_mut() {
            if matches!(f.status, FileStatus::Downloading | FileStatus::Verifying) {
                f.status = FileStatus::Queued;
                changed_files.push(f.clone());
            }
        }
        deps.db.save_tasks(&changed_tasks)?;
        deps.db.save_files(&changed_files)?;

        let providers = deps.providers.iter().map(|p| (p.kind(), p.clone())).collect();
        let limiter = SpeedLimiter::new(settings.speed_limit_bytes());
        Ok(Engine {
            inner: Arc::new(Inner {
                deps,
                timings,
                providers,
                state: Mutex::new(State {
                    settings,
                    order,
                    tasks,
                    files,
                    workers: HashMap::new(),
                    progress: HashMap::new(),
                    meters: HashMap::new(),
                    network: NetworkState::default(),
                    volumes: Vec::new(),
                    volumes_known: false,
                    missing_volumes: HashSet::new(),
                    auth_notified: HashSet::new(),
                    completed_this_session: false,
                }),
                wake: Notify::new(),
                storage_wake: Notify::new(),
                network_wake: Notify::new(),
                reconcile_lock: tokio::sync::Mutex::new(()),
                limiter,
                sessions: Mutex::new(HashMap::new()),
                started: AtomicBool::new(false),
            }),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        lock_state(&self.inner.state)
    }

    fn sessions(&self) -> MutexGuard<'_, HashMap<String, LinkSession>> {
        self.inner.sessions.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn sink(&self) -> &dyn EventSink {
        self.inner.deps.sink.as_ref()
    }

    fn db(&self) -> &Database {
        self.inner.deps.db.as_ref()
    }

    pub fn wake(&self) {
        self.inner.wake.notify_one();
    }

    fn provider(&self, kind: ProviderKind) -> AppResult<Arc<dyn CloudProvider>> {
        self.inner
            .providers
            .get(&kind)
            .cloned()
            .ok_or_else(|| AppError::new("unsupported", format!("{} isn't available.", kind.display_name())))
    }

    fn provider_error(&self, kind: ProviderKind, e: ProviderError) -> AppError {
        let code = match &e {
            ProviderError::AuthRequired => "auth_required",
            ProviderError::AccessDenied(_) | ProviderError::NotFound => "access_denied",
            ProviderError::RateLimited { .. } | ProviderError::Unavailable(_) => "unavailable",
            ProviderError::Network(_) => "network",
            ProviderError::QuotaExceeded(_) => "quota",
            ProviderError::NotConfigured(_) => "not_configured",
            ProviderError::Invalid(_) => "provider",
        };
        AppError::new(code, e.user_message(kind)).with_provider(kind)
    }

    async fn creds(&self, account: Option<&str>, force: bool) -> Result<Creds, ProviderError> {
        match account {
            Some(a) => Ok(Creds::bearer(self.inner.deps.tokens.access_token(a, force).await?)),
            None => Ok(Creds::default()),
        }
    }

    fn toast(&self, t: Toast) {
        events::emit(self.sink(), events::TOAST, &t);
        if t.native && self.lock().settings.notifications {
            self.sink().native_notification(&t.title, &t.message);
        }
    }

    fn emit_task(&self, id: i64) {
        let view = {
            let st = self.lock();
            st.tasks.get(&id).map(|t| task_view(&st, t, Instant::now()))
        };
        if let Some(v) = view {
            events::emit(self.sink(), events::TASK_UPSERT, &v);
        }
    }

    fn persist_task(&self, id: i64) {
        let t = self.lock().tasks.get(&id).cloned();
        if let Some(t) = t {
            if let Err(e) = self.db().save_task(&t) {
                crate::dlog!("save task failed: {e}");
            }
        }
    }

    fn persist_files(&self, ids: &[i64]) {
        let files: Vec<FileRec> = {
            let st = self.lock();
            ids.iter().filter_map(|id| st.files.get(id).cloned()).collect()
        };
        if let Err(e) = self.db().save_files(&files) {
            crate::dlog!("save files failed: {e}");
        }
    }

    // ---- lifecycle -------------------------------------------------------

    /// Starts the background loops. Safe to call more than once.
    pub async fn start(&self) {
        if self.inner.started.swap(true, Ordering::SeqCst) {
            return;
        }
        self.refresh_volumes().await;
        self.check_network().await;
        self.verify_partials().await;
        self.process_pending_cleanups().await;

        let e = self.clone();
        tokio::spawn(async move { e.reconcile_loop().await });
        let e = self.clone();
        tokio::spawn(async move { e.progress_loop().await });
        let e = self.clone();
        tokio::spawn(async move { e.storage_loop().await });
        let e = self.clone();
        tokio::spawn(async move { e.network_loop().await });
        self.wake();
    }

    async fn reconcile_loop(self) {
        loop {
            tokio::select! {
                _ = self.inner.wake.notified() => {}
                _ = tokio::time::sleep(self.inner.timings.reconcile) => {}
            }
            self.reconcile().await;
        }
    }

    async fn storage_loop(self) {
        loop {
            tokio::select! {
                _ = self.inner.storage_wake.notified() => {}
                _ = tokio::time::sleep(self.inner.timings.storage) => {}
            }
            self.refresh_volumes().await;
        }
    }

    async fn network_loop(self) {
        loop {
            let online = self.lock().network.online;
            let wait = if online {
                self.inner.timings.network_online
            } else {
                self.inner.timings.network_offline
            };
            tokio::select! {
                _ = self.inner.network_wake.notified() => {}
                _ = tokio::time::sleep(wait) => {}
            }
            self.check_network().await;
        }
    }

    async fn progress_loop(self) {
        let mut ticker = tokio::time::interval(self.inner.timings.progress);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last = Instant::now();
        let mut n: u64 = 0;
        loop {
            ticker.tick().await;
            let now = Instant::now();
            let elapsed = now.duration_since(last);
            last = now;
            n += 1;
            let (event, persist) = {
                let mut guard = self.lock();
                collect_progress(&mut guard, elapsed, n % 8 == 0)
            };
            if let Some(ev) = event {
                events::emit(self.sink(), events::PROGRESS, &ev);
            }
            if !persist.is_empty() {
                if let Err(e) = self.db().save_progress(&persist) {
                    crate::dlog!("save progress failed: {e}");
                }
            }
        }
    }

    // ---- monitors ----------------------------------------------------------

    async fn probe_volumes(&self) -> Vec<VolumeInfo> {
        let probe = self.inner.deps.volumes.clone();
        tokio::task::spawn_blocking(move || probe.volumes())
            .await
            .unwrap_or_default()
    }

    pub async fn refresh_volumes(&self) {
        let vols = self.probe_volumes().await;
        let (remapped, newly_missing, reconnected, changed) = {
            let mut guard = self.lock();
            let st = &mut *guard;
            let changed = st.volumes != vols || !st.volumes_known;
            st.volumes = vols.clone();
            st.volumes_known = true;
            let mut remapped = Vec::new();
            let mut missing_now: HashSet<String> = HashSet::new();
            let mut labels: HashMap<String, String> = HashMap::new();
            for id in &st.order {
                let Some(t) = st.tasks.get_mut(id) else { continue };
                if t.status.is_terminal() {
                    continue;
                }
                labels.insert(t.volume_id.clone(), t.volume_label.clone());
                if t.volume_id.starts_with("path:") {
                    if !t.dest_root.exists() {
                        missing_now.insert(t.volume_id.clone());
                    }
                    continue;
                }
                match vols.iter().find(|v| v.id == t.volume_id) {
                    Some(v) => {
                        let root = v.mount_point.join(&t.volume_rel);
                        if path_key(&root) != path_key(&t.dest_root) {
                            t.dest_root = root;
                            remapped.push(t.id);
                        }
                    }
                    None => {
                        missing_now.insert(t.volume_id.clone());
                    }
                }
            }
            let newly: Vec<(String, String)> = missing_now
                .difference(&st.missing_volumes)
                .map(|id| (id.clone(), labels.get(id).cloned().unwrap_or_default()))
                .collect();
            // Only report drives that are actually back (a task finishing or
            // being cancelled also removes its drive from the missing set).
            let back: Vec<(String, String)> = st
                .missing_volumes
                .difference(&missing_now)
                .filter(|id| {
                    vols.iter().any(|v| &v.id == *id)
                        || id.strip_prefix("path:").map_or(false, |p| Path::new(p).exists())
                })
                .map(|id| {
                    let label = vols
                        .iter()
                        .find(|v| &v.id == id)
                        .map(|v| v.label.clone())
                        .or_else(|| labels.get(id).cloned())
                        .unwrap_or_default();
                    (id.clone(), label)
                })
                .collect();
            st.missing_volumes = missing_now;
            (remapped, newly, back, changed)
        };

        for id in &remapped {
            self.persist_task(*id);
            self.emit_task(*id);
        }
        if changed {
            events::emit(self.sink(), events::STORAGE, &vols);
        }
        for (_, label) in &newly_missing {
            self.toast(
                Toast::new(
                    "drive_disconnected",
                    Level::Warning,
                    "Drive disconnected",
                    format!("{label} was disconnected. Its downloads are paused and partial files are kept."),
                )
                .native(),
            );
        }
        for (_, label) in &reconnected {
            self.toast(
                Toast::new(
                    "drive_reconnected",
                    Level::Success,
                    "Drive reconnected",
                    format!("{label} is back. Paused downloads will continue."),
                )
                .native(),
            );
        }
        if changed || !reconnected.is_empty() {
            // Cleanups wait for their own drive; any change in the mounted
            // drives may be the one they are waiting for.
            self.process_pending_cleanups().await;
        }
        if changed || !remapped.is_empty() || !newly_missing.is_empty() || !reconnected.is_empty() {
            self.wake();
        }
    }

    pub async fn check_network(&self) {
        let ns = self.inner.deps.network.check().await;
        let prev = {
            let mut st = self.lock();
            let prev = st.network.clone();
            st.network = ns.clone();
            prev
        };
        if prev == ns {
            return;
        }
        events::emit(self.sink(), events::NETWORK, &ns);
        if prev.online && !ns.online {
            self.toast(
                Toast::new(
                    "network_lost",
                    Level::Warning,
                    "Network connection lost",
                    "Downloads are paused and will continue when you're back online.",
                )
                .native(),
            );
        } else if prev.checked && !prev.online && ns.online {
            self.toast(
                Toast::new("network_restored", Level::Success, "Network connection restored", "Resuming downloads.")
                    .native(),
            );
        }
        self.wake();
    }

    /// After a restart, trust the bytes actually on disk, not the database.
    async fn verify_partials(&self) {
        let checks: Vec<(i64, PathBuf, Option<u64>)> = {
            let st = self.lock();
            let mut v = Vec::new();
            for t in st.tasks.values() {
                if t.status.is_terminal() || !volume_present(&st, t) {
                    continue;
                }
                for fid in &t.file_ids {
                    if let Some(f) = st.files.get(fid) {
                        if !f.status.is_terminal() {
                            let part = t.dest_root.join(fsutil::part_path_for(&f.local_rel));
                            v.push((f.id, part, f.size));
                        }
                    }
                }
            }
            v
        };
        let results = tokio::task::spawn_blocking(move || {
            checks
                .into_iter()
                .map(|(id, part, size)| {
                    let len = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
                    (id, size.map(|s| len.min(s)).unwrap_or(len))
                })
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default();
        let mut changed = Vec::new();
        {
            let mut st = self.lock();
            for (id, len) in results {
                if let Some(f) = st.files.get_mut(&id) {
                    if f.downloaded != len {
                        f.downloaded = len;
                        changed.push(id);
                    }
                }
            }
        }
        self.persist_files(&changed);
    }

    async fn process_pending_cleanups(&self) {
        let rows = match self.db().pending_cleanups() {
            Ok(r) => r,
            Err(_) => return,
        };
        if rows.is_empty() {
            return;
        }
        let vols = self.lock().volumes.clone();
        let mut done_labels: Vec<String> = Vec::new();
        for row in rows {
            let (root, label) = if let Some(p) = row.volume_id.strip_prefix("path:") {
                (PathBuf::from(p), p.to_string())
            } else {
                match vols.iter().find(|v| v.id == row.volume_id) {
                    Some(v) => (v.mount_point.join(&row.volume_rel), v.label.clone()),
                    None => continue,
                }
            };
            if !root.exists() && row.volume_id.starts_with("path:") {
                continue;
            }
            let rel = row.local_rel.clone();
            let root2 = root.clone();
            let res = tokio::task::spawn_blocking(move || cleanup::delete_part(&root2, &rel)).await;
            match res {
                Ok(Ok(CleanupOutcome::Deleted)) | Ok(Ok(CleanupOutcome::AlreadyGone)) => {
                    let _ = self.db().remove_pending_cleanup(row.id);
                    let _ = self.db().remove_part(row.file_id);
                    if !done_labels.contains(&label) {
                        done_labels.push(label);
                    }
                }
                Ok(Ok(CleanupOutcome::DestinationUnavailable)) => {
                    // The drive is back but the folder is gone: nothing left.
                    let _ = self.db().remove_pending_cleanup(row.id);
                    let _ = self.db().remove_part(row.file_id);
                }
                Ok(Err(e)) => crate::dlog!("pending cleanup refused: {e}"),
                Err(_) => {}
            }
        }
        for label in done_labels {
            self.toast(Toast::new(
                "cleanup_done",
                Level::Info,
                "Cleanup finished",
                format!("Partial files from cancelled downloads were deleted from {label}."),
            ));
        }
    }

    // ---- scheduling -------------------------------------------------------

    pub async fn reconcile(&self) {
        let _guard = self.inner.reconcile_lock.lock().await;
        let now = Instant::now();
        let mut toasts: Vec<Toast> = Vec::new();
        let (to_start, changed) = {
            let mut guard = self.lock();
            let st = &mut *guard;

            let ids = st.order.clone();
            let mut changed: Vec<TaskRec> = Vec::new();
            for id in &ids {
                if let Some((rec, mut ts)) = finalize_task_locked(st, *id) {
                    changed.push(rec);
                    toasts.append(&mut ts);
                }
            }

            let plan_tasks: Vec<PlanTask> = st
                .order
                .iter()
                .filter_map(|id| st.tasks.get(id))
                .map(|t| {
                    let files: Vec<&FileRec> = t.file_ids.iter().filter_map(|fid| st.files.get(fid)).collect();
                    PlanTask {
                        id: t.id,
                        status: t.status,
                        provider: t.provider,
                        volume: t.volume_id.clone(),
                        remaining_bytes: files.iter().map(|f| f.remaining()).sum(),
                        files: files
                            .iter()
                            .map(|f| PlanFile {
                                id: f.id,
                                status: f.status,
                                running: st.workers.contains_key(&f.id),
                                retry_ready: f.retry_at.map_or(true, |at| at <= now),
                            })
                            .collect(),
                    }
                })
                .collect();
            let cond = conditions(st);
            let plan = scheduler::plan(&plan_tasks, &st.settings.limits(), &cond);

            for (tid, status) in &plan.status_changes {
                if let Some(t) = st.tasks.get_mut(tid) {
                    let before = t.status;
                    t.status = *status;
                    if *status != TaskStatus::Failed {
                        t.error = None;
                    }
                    if *status == TaskStatus::PausedStorage && before != TaskStatus::PausedStorage {
                        toasts.push(
                            Toast::new(
                                "storage_insufficient",
                                Level::Warning,
                                "Not enough storage",
                                format!(
                                    "{} · {} is paused until {} has enough free space.",
                                    t.code, t.name, t.volume_label
                                ),
                            )
                            .native(),
                        );
                    }
                    changed.push(t.clone());
                }
            }

            let run: HashSet<i64> = plan.run.iter().map(|(_, f)| *f).collect();
            for (fid, w) in st.workers.iter() {
                // Never overwrite a pending Cancel with a Pause.
                if !run.contains(fid) && w.stop.borrow().is_none() {
                    let _ = w.stop.send(Some(StopReason::Pause));
                }
            }
            let to_start: Vec<(i64, i64)> = plan
                .run
                .iter()
                .filter(|(_, f)| !st.workers.contains_key(f))
                .copied()
                .collect();
            (to_start, changed)
        };

        if !changed.is_empty() {
            if let Err(e) = self.db().save_tasks(&changed) {
                crate::dlog!("save tasks failed: {e}");
            }
            for t in &changed {
                self.emit_task(t.id);
            }
        }
        for t in toasts {
            self.toast(t);
        }
        for (tid, fid) in to_start {
            self.spawn_worker(tid, fid);
        }
    }

    fn spawn_worker(&self, task_id: i64, file_id: i64) {
        let (stop_tx, stop_rx) = watch::channel(None);
        let (done_tx, done_rx) = watch::channel(false);
        let progress = {
            let mut guard = self.lock();
            let st = &mut *guard;
            let Some(f) = st.files.get_mut(&file_id) else { return };
            f.status = FileStatus::Downloading;
            f.error = None;
            let prog = Arc::new(FileProgress::new(f.downloaded, f.size));
            let downloaded = f.downloaded;
            st.workers.insert(
                file_id,
                WorkerHandle {
                    stop: stop_tx,
                    done: done_rx,
                },
            );
            st.progress.insert(file_id, prog.clone());
            st.meters.insert(file_id, SpeedMeter::new(downloaded));
            prog
        };
        self.persist_files(&[file_id]);
        self.emit_task(task_id);
        let engine = self.clone();
        tokio::spawn(async move {
            let outcome = engine.run_file(task_id, file_id, progress.clone(), stop_rx).await;
            engine.on_worker_done(task_id, file_id, outcome, &progress).await;
            let _ = done_tx.send(true);
        });
    }

    fn ensure_dirs(&self, task_id: i64, dest_root: &Path, local_rel: &Path) -> std::io::Result<()> {
        // Only recreate the destination itself (the user may have removed
        // it); its parent must already exist. Several files of a task can
        // start at the same moment, so a folder another download has just
        // created is fine.
        fsutil::create_dir_if_missing(dest_root)?;
        if let Some(parent) = local_rel.parent() {
            let mut cur = PathBuf::new();
            for comp in parent.components() {
                cur.push(comp);
                if fsutil::create_dir_if_missing(&dest_root.join(&cur))? {
                    let _ = self.db().record_created_dir(task_id, &cur);
                }
            }
        }
        Ok(())
    }

    async fn run_file(
        &self,
        task_id: i64,
        file_id: i64,
        progress: Arc<FileProgress>,
        mut stop: watch::Receiver<Option<StopReason>>,
    ) -> TransferOutcome {
        let info = {
            let st = self.lock();
            let (Some(t), Some(f)) = (st.tasks.get(&task_id), st.files.get(&file_id)) else {
                return TransferOutcome::Failed("This download no longer exists.".into());
            };
            FileJobInfo {
                provider: t.provider,
                account: t.account_id.clone(),
                dest_root: t.dest_root.clone(),
                local_rel: f.local_rel.clone(),
                remote: RemoteRef {
                    id: f.remote_id.clone(),
                    drive_id: f.drive_id.clone(),
                    resource_key: f.resource_key.clone(),
                    export_mime: f.export_mime.clone(),
                },
                size: f.size,
                checksum: f.checksum.clone(),
                version: f.version.clone(),
                restart_approved: f.restart_approved,
                replace: t.replace_existing,
                is_export: f.export_mime.is_some(),
                present: volume_present(&st, t),
            }
        };
        if !info.present || info.destination_unreachable() {
            return TransferOutcome::DriveMissing;
        }
        if !fsutil::is_safe_relative(&info.local_rel) {
            return TransferOutcome::Failed("The file path isn't safe to write.".into());
        }
        let part_rel = fsutil::part_path_for(&info.local_rel);

        let engine = self.clone();
        let root = info.dest_root.clone();
        let rel = info.local_rel.clone();
        match tokio::task::spawn_blocking(move || engine.ensure_dirs(task_id, &root, &rel)).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return transfer::outcome_from_io(&e),
            Err(_) => return TransferOutcome::Failed("Couldn't prepare the destination folder.".into()),
        }
        // Register ownership before the partial file is created.
        if let Err(e) = self.db().record_part(file_id, task_id, &part_rel, now_millis()) {
            return TransferOutcome::Failed(format!("Couldn't record the download: {e}"));
        }
        let provider = match self.provider(info.provider) {
            Ok(p) => p,
            Err(e) => return TransferOutcome::Failed(e.message),
        };
        let resolver = ProviderResolver {
            provider,
            tokens: self.inner.deps.tokens.clone(),
            account: info.account.clone(),
            remote: info.remote.clone(),
        };
        let job = TransferJob {
            part_path: info.dest_root.join(&part_rel),
            final_path: info.dest_root.join(&info.local_rel),
            expected_size: info.size,
            checksum: info.checksum.clone(),
            known_version: info.version.clone(),
            restart_approved: info.restart_approved,
            replace_existing: info.replace,
            allow_silent_restart: info.is_export || info.size.map_or(false, |s| s < SILENT_RESTART_LIMIT),
        };
        transfer::run_transfer(
            &self.inner.deps.http,
            &resolver,
            &job,
            &progress,
            &self.inner.limiter,
            &mut stop,
        )
        .await
    }

    async fn on_worker_done(&self, task_id: i64, file_id: i64, outcome: TransferOutcome, progress: &FileProgress) {
        let mut toasts: Vec<Toast> = Vec::new();
        let mut need_network_check = false;
        let mut need_storage_check = false;
        let mut drop_part_record = false;
        let mut delete_corrupt = false;
        let retry_delay = self.inner.timings.network_retry_delay;
        {
            let mut guard = self.lock();
            let st = &mut *guard;
            st.workers.remove(&file_id);
            st.progress.remove(&file_id);
            st.meters.remove(&file_id);
            let max_attempts = st.settings.retry_attempts;
            let (provider, dest_root, task_label) = match st.tasks.get(&task_id) {
                Some(t) => (t.provider, Some(t.dest_root.clone()), format!("{} · {}", t.code, t.name)),
                None => (ProviderKind::Google, None, String::new()),
            };
            let Some(f) = st.files.get_mut(&file_id) else { return };
            let active = matches!(f.status, FileStatus::Downloading | FileStatus::Verifying);
            let now = Instant::now();
            if f.status != FileStatus::Completed {
                f.downloaded = progress.downloaded();
            }
            if !matches!(outcome, TransferOutcome::NeedsPermission(_)) {
                if let Some((version, size)) = progress.observed() {
                    if version.is_some() {
                        f.version = version;
                    }
                    if f.size.is_none() {
                        f.size = size;
                    }
                }
            }
            match outcome {
                TransferOutcome::Completed { final_path, bytes } => {
                    f.status = FileStatus::Completed;
                    f.downloaded = bytes;
                    if f.size.is_none() {
                        f.size = Some(bytes);
                    }
                    f.completed_at = Some(now_millis());
                    f.error = None;
                    f.retry_at = None;
                    f.attempts = 0;
                    if let Some(root) = &dest_root {
                        if let Ok(rel) = final_path.strip_prefix(root) {
                            f.local_rel = rel.to_path_buf();
                        }
                    }
                    drop_part_record = true;
                }
                TransferOutcome::Stopped(_) => {
                    if active {
                        f.status = FileStatus::Queued;
                    }
                }
                TransferOutcome::NeedsPermission(msg) => {
                    if active {
                        f.status = FileStatus::NeedsPermission;
                        f.error = Some(msg);
                        toasts.push(Toast::new(
                            "needs_permission",
                            Level::Warning,
                            "Restart needed",
                            format!("{}: {}", f.name, f.error.clone().unwrap_or_default()),
                        ));
                    }
                }
                TransferOutcome::Retryable {
                    message,
                    retry_after,
                    network,
                } => {
                    if active {
                        f.status = FileStatus::Queued;
                        if network {
                            f.retry_at = Some(now + retry_delay);
                            f.error = Some(format!("{message} Waiting to reconnect…"));
                            need_network_check = true;
                        } else {
                            f.attempts += 1;
                            if f.attempts > max_attempts {
                                f.status = FileStatus::Failed;
                                f.error = Some(format!("{message} Gave up after {max_attempts} retries."));
                                toasts.push(
                                    Toast::new(
                                        "download_failed",
                                        Level::Error,
                                        "Download failed",
                                        format!("{}: {}", f.name, f.error.clone().unwrap_or_default()),
                                    )
                                    .native(),
                                );
                            } else {
                                let wait = retry_after.unwrap_or_else(|| rate::backoff(f.attempts, rand::random::<f64>()));
                                f.retry_at = Some(now + wait);
                                f.error = Some(format!("{message} Retrying automatically."));
                            }
                        }
                    }
                }
                TransferOutcome::Failed(msg) => {
                    if active {
                        f.status = FileStatus::Failed;
                        f.error = Some(msg);
                        toasts.push(
                            Toast::new(
                                "download_failed",
                                Level::Error,
                                "Download failed",
                                format!("{}: {}", f.name, f.error.clone().unwrap_or_default()),
                            )
                            .native(),
                        );
                    }
                }
                TransferOutcome::ChecksumMismatch => {
                    if active {
                        f.status = FileStatus::Failed;
                        f.error = Some(format!(
                            "The downloaded file didn't match the checksum from {}. Retry to download it again.",
                            provider.display_name()
                        ));
                        delete_corrupt = true;
                        toasts.push(
                            Toast::new(
                                "download_failed",
                                Level::Error,
                                "Verification failed",
                                format!("{}: {}", f.name, f.error.clone().unwrap_or_default()),
                            )
                            .native(),
                        );
                    }
                }
                TransferOutcome::AuthRequired => {
                    if active {
                        f.status = FileStatus::Failed;
                        f.error = Some(format!(
                            "Your {} sign-in has expired or was revoked. Reconnect the account in Settings, then retry.",
                            provider.display_name()
                        ));
                        if st.auth_notified.insert(task_id) {
                            toasts.push(
                                Toast::new(
                                    "auth_required",
                                    Level::Warning,
                                    "Authentication required",
                                    format!("{task_label}: sign in to {} again to continue.", provider.display_name()),
                                )
                                .native(),
                            );
                        }
                    }
                }
                TransferOutcome::StorageFull => {
                    if active {
                        f.status = FileStatus::Queued;
                        f.retry_at = Some(now + Duration::from_secs(5));
                        need_storage_check = true;
                    }
                }
                TransferOutcome::DriveMissing => {
                    if active {
                        f.status = FileStatus::Queued;
                        f.retry_at = Some(now + Duration::from_secs(3));
                        need_storage_check = true;
                    }
                }
            }
        }

        if drop_part_record {
            let _ = self.db().remove_part(file_id);
        }
        if delete_corrupt {
            let _ = self.cleanup_file(file_id).await;
        }
        self.persist_files(&[file_id]);
        let finalized = {
            let mut guard = self.lock();
            finalize_task_locked(&mut guard, task_id)
        };
        if let Some((rec, ts)) = finalized {
            let _ = self.db().save_task(&rec);
            toasts.extend(ts);
        }
        self.emit_task(task_id);
        for t in toasts {
            self.toast(t);
        }
        if need_network_check {
            self.inner.network_wake.notify_one();
        }
        if need_storage_check {
            self.inner.storage_wake.notify_one();
        }
        self.wake();
    }

    /// Deletes a file's registered partial file after verifying ownership.
    async fn cleanup_file(&self, file_id: i64) -> CleanupReport {
        let info = {
            let st = self.lock();
            let Some(f) = st.files.get(&file_id) else { return CleanupReport::Nothing };
            let Some(t) = st.tasks.get(&f.task_id) else { return CleanupReport::Nothing };
            (
                t.id,
                t.dest_root.clone(),
                t.volume_id.clone(),
                t.volume_rel.clone(),
                volume_present(&st, t),
            )
        };
        let (task_id, dest_root, volume_id, volume_rel, present) = info;
        let part_rel = match self.db().part_for(file_id) {
            Ok(Some(p)) => p,
            _ => {
                if let Some(f) = self.lock().files.get_mut(&file_id) {
                    f.downloaded = 0;
                }
                return CleanupReport::Nothing;
            }
        };
        let mark_pending = |engine: &Engine| {
            let _ = engine
                .db()
                .add_pending_cleanup(&volume_id, &volume_rel, &part_rel, task_id, file_id, now_millis());
            CleanupReport::Pending
        };
        if !present {
            return mark_pending(self);
        }
        let root = dest_root.clone();
        let rel = part_rel.clone();
        let res = tokio::task::spawn_blocking(move || cleanup::delete_part(&root, &rel)).await;
        match res {
            Ok(Ok(CleanupOutcome::Deleted)) | Ok(Ok(CleanupOutcome::AlreadyGone)) => {
                let _ = self.db().remove_part(file_id);
                if let Some(f) = self.lock().files.get_mut(&file_id) {
                    f.downloaded = 0;
                }
                CleanupReport::Deleted
            }
            Ok(Ok(CleanupOutcome::DestinationUnavailable)) => {
                // Folder missing: either the drive just went away (keep the
                // cleanup for later) or the user removed the folder.
                let vols = self.probe_volumes().await;
                let gone = !volume_id.starts_with("path:") && !vols.iter().any(|v| v.id == volume_id);
                if gone {
                    mark_pending(self)
                } else {
                    let _ = self.db().remove_part(file_id);
                    CleanupReport::Nothing
                }
            }
            Ok(Err(e)) => CleanupReport::Kept(e.to_string()),
            Err(_) => CleanupReport::Kept("internal error".into()),
        }
    }

    // ---- public API (called by Tauri commands) -----------------------------

    pub fn snapshot(&self) -> Snapshot {
        let st = self.lock();
        let now = Instant::now();
        Snapshot {
            tasks: st
                .order
                .iter()
                .filter_map(|id| st.tasks.get(id))
                .map(|t| task_view(&st, t, now))
                .collect(),
            settings: st.settings.clone(),
            network: st.network.clone(),
            volumes: st.volumes.clone(),
        }
    }

    pub fn settings(&self) -> Settings {
        self.lock().settings.clone()
    }

    pub fn update_settings(&self, new: Settings) -> AppResult<Settings> {
        let mut new = new.sanitized();
        {
            let mut st = self.lock();
            new.global_paused = st.settings.global_paused;
            st.settings = new.clone();
        }
        self.db().set_setting(SETTINGS_KEY, &serde_json::to_string(&new)?)?;
        self.inner.limiter.set_rate(new.speed_limit_bytes());
        events::emit(self.sink(), events::SETTINGS, &new);
        self.wake();
        Ok(new)
    }

    fn save_settings(&self) {
        let s = self.settings();
        if let Ok(json) = serde_json::to_string(&s) {
            let _ = self.db().set_setting(SETTINGS_KEY, &json);
        }
        events::emit(self.sink(), events::SETTINGS, &s);
    }

    pub async fn analyse_link(&self, link: &str) -> AppResult<LinkAnalysis> {
        let target = links::detect(link).map_err(|e| AppError::new("invalid_link", e.message()))?;
        let kind = target.provider();
        let provider = self.provider(kind)?;

        let mut candidates: Vec<Option<String>> = Vec::new();
        if provider.supports_anonymous() {
            candidates.push(None);
        }
        for id in self.inner.deps.tokens.account_ids(kind) {
            candidates.push(Some(id));
        }
        let has_accounts = candidates.iter().any(|c| c.is_some());
        if candidates.is_empty() {
            return Err(AppError::new(
                "auth_required",
                format!("Sign in to {} to open this link.", kind.display_name()),
            )
            .with_provider(kind));
        }

        let mut last: Option<ProviderError> = None;
        for account in candidates {
            let creds = match self.creds(account.as_deref(), false).await {
                Ok(c) => c,
                Err(e) => {
                    last = Some(e);
                    continue;
                }
            };
            match with_retries(|| provider.resolve(&target, &creds)).await {
                Ok(root) => {
                    let page = if root.is_folder {
                        Some(
                            with_retries(|| provider.list_children(&root, None, &creds))
                                .await
                                .map_err(|e| self.provider_error(kind, e))?,
                        )
                    } else {
                        None
                    };
                    let session_id = random_string(24);
                    let mut items = HashMap::new();
                    items.insert(root.id.clone(), root.clone());
                    if let Some(p) = &page {
                        for it in &p.items {
                            items.insert(it.id.clone(), it.clone());
                        }
                    }
                    let account_email = account
                        .as_deref()
                        .and_then(|a| a.split_once(':'))
                        .map(|(_, e)| e.to_string());
                    self.sessions().insert(
                        session_id.clone(),
                        LinkSession {
                            provider: kind,
                            account_id: account,
                            root: root.clone(),
                            items,
                        },
                    );
                    return Ok(LinkAnalysis {
                        session_id,
                        provider: kind,
                        root,
                        page,
                        account_email,
                    });
                }
                Err(e) if e.is_access() => {
                    last = Some(e);
                }
                Err(e) => return Err(self.provider_error(kind, e)),
            }
        }

        let name = kind.display_name();
        Err(match last {
            Some(ProviderError::NotConfigured(m)) => AppError::new("not_configured", m).with_provider(kind),
            Some(ProviderError::Network(_)) => self.provider_error(kind, ProviderError::Network(String::new())),
            _ if !has_accounts => AppError::new(
                "auth_required",
                format!("This link isn't public. Sign in to a {name} account that has access."),
            )
            .with_provider(kind),
            Some(ProviderError::AuthRequired) => AppError::new(
                "auth_required",
                format!("Your {name} sign-in has expired. Reconnect your account to open this link."),
            )
            .with_provider(kind),
            _ => AppError::new(
                "access_denied",
                format!(
                    "None of your connected {name} accounts can open this link. Ask the owner to share it with you, \
                     or connect the account it was shared with."
                ),
            )
            .with_provider(kind),
        })
    }

    fn session_folder(&self, session_id: &str, folder_id: &str) -> AppResult<(ProviderKind, Option<String>, RemoteItem)> {
        let s = self.sessions();
        let sess = s
            .get(session_id)
            .ok_or_else(|| AppError::new("session_expired", "This link session expired. Paste the link again."))?;
        let folder = sess
            .items
            .get(folder_id)
            .cloned()
            .ok_or_else(|| AppError::not_found("This folder"))?;
        Ok((sess.provider, sess.account_id.clone(), folder))
    }

    pub async fn list_folder(&self, session_id: &str, folder_id: &str, page_token: Option<String>) -> AppResult<Page> {
        let (kind, account, folder) = self.session_folder(session_id, folder_id)?;
        let provider = self.provider(kind)?;
        let creds = self
            .creds(account.as_deref(), false)
            .await
            .map_err(|e| self.provider_error(kind, e))?;
        let page = with_retries(|| provider.list_children(&folder, page_token.as_deref(), &creds))
            .await
            .map_err(|e| self.provider_error(kind, e))?;
        if let Some(sess) = self.sessions().get_mut(session_id) {
            for it in &page.items {
                sess.items.insert(it.id.clone(), it.clone());
            }
        }
        Ok(page)
    }

    /// Every item below a folder (for recursive selection and totals).
    pub async fn scan_folder(&self, session_id: &str, folder_id: &str) -> AppResult<Vec<RemoteItem>> {
        let (kind, account, folder) = self.session_folder(session_id, folder_id)?;
        let provider = self.provider(kind)?;
        let creds = self
            .creds(account.as_deref(), false)
            .await
            .map_err(|e| self.provider_error(kind, e))?;
        let mut out: Vec<RemoteItem> = Vec::new();
        let mut queue = vec![folder];
        while let Some(dir) = queue.pop() {
            let mut token: Option<String> = None;
            loop {
                let page = with_retries(|| provider.list_children(&dir, token.as_deref(), &creds))
                    .await
                    .map_err(|e| self.provider_error(kind, e))?;
                for it in page.items {
                    if it.is_folder {
                        queue.push(it.clone());
                    }
                    out.push(it);
                }
                if out.len() > MAX_SCAN_ITEMS {
                    return Err(AppError::new(
                        "too_large",
                        "This folder has too many items to scan at once. Open a subfolder instead.",
                    ));
                }
                match page.next_page_token {
                    Some(t) => token = Some(t),
                    None => break,
                }
            }
        }
        if let Some(sess) = self.sessions().get_mut(session_id) {
            for it in &out {
                sess.items.insert(it.id.clone(), it.clone());
            }
        }
        Ok(out)
    }

    fn selected_items(
        &self,
        session_id: &str,
        file_ids: &[String],
    ) -> AppResult<(ProviderKind, Option<String>, RemoteItem, Vec<RemoteItem>)> {
        let s = self.sessions();
        let sess = s
            .get(session_id)
            .ok_or_else(|| AppError::new("session_expired", "This link session expired. Paste the link again."))?;
        let mut seen = HashSet::new();
        let mut items = Vec::new();
        for id in file_ids {
            if !seen.insert(id.clone()) {
                continue;
            }
            if let Some(it) = sess.items.get(id) {
                if !it.is_folder && it.downloadable {
                    items.push(it.clone());
                }
            }
        }
        Ok((sess.provider, sess.account_id.clone(), sess.root.clone(), items))
    }

    fn active_paths(&self) -> HashSet<String> {
        let st = self.lock();
        let mut out = HashSet::new();
        for t in st.tasks.values() {
            if t.status.is_terminal() {
                continue;
            }
            for fid in &t.file_ids {
                if let Some(f) = st.files.get(fid) {
                    if !f.status.is_terminal() {
                        out.insert(path_key(&t.dest_root.join(&f.local_rel)));
                    }
                }
            }
        }
        out
    }

    pub fn check_conflicts(&self, session_id: &str, file_ids: &[String], destination: &str) -> AppResult<Vec<ConflictView>> {
        let (_, _, _, items) = self.selected_items(session_id, file_ids)?;
        let dest = validate_destination(destination)?;
        let active = self.active_paths();
        let rels = plan_paths(&items);
        Ok(items
            .iter()
            .zip(rels)
            .filter_map(|(it, rel)| {
                let full = dest.join(&rel);
                if full.exists() || active.contains(&path_key(&full)) {
                    Some(ConflictView {
                        file_id: it.id.clone(),
                        name: it.name.clone(),
                        local_path: full.to_string_lossy().to_string(),
                    })
                } else {
                    None
                }
            })
            .collect())
    }

    pub async fn add_task(&self, req: AddTaskRequest) -> AppResult<TaskView> {
        let (kind, account, root, items) = self.selected_items(&req.session_id, &req.file_ids)?;
        if items.is_empty() {
            return Err(AppError::invalid("Select at least one file to download."));
        }
        let dest = validate_destination(&req.destination)?;
        let vols = self.probe_volumes().await;
        let (volume_id, volume_label, volume_rel) = match find_volume(&vols, &dest) {
            Some(v) => (
                v.id.clone(),
                v.label.clone(),
                relative_to_mount(&dest, &v.mount_point, CASE_INSENSITIVE_PATHS).unwrap_or_default(),
            ),
            None => (
                format!("path:{}", dest.to_string_lossy()),
                dest.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| dest.to_string_lossy().to_string()),
                PathBuf::new(),
            ),
        };

        let active = self.active_paths();
        let rels = plan_paths(&items);
        let mut taken: HashSet<String> = rels.iter().map(|r| path_key(&dest.join(r))).collect();
        let now = now_millis();
        let mut files = Vec::with_capacity(items.len());
        for (i, (it, rel)) in items.iter().zip(rels).enumerate() {
            let full = dest.join(&rel);
            let mut local_rel = rel.clone();
            let mut status = FileStatus::Queued;
            let clashes_active = active.contains(&path_key(&full));
            if clashes_active || (full.exists() && req.conflict_policy == ConflictPolicy::Rename) {
                taken.remove(&path_key(&full));
                let unique = fsutil::unique_path(&full, |p| {
                    p.exists() || active.contains(&path_key(p)) || taken.contains(&path_key(p))
                });
                taken.insert(path_key(&unique));
                local_rel = unique.strip_prefix(&dest).map(|p| p.to_path_buf()).unwrap_or(rel);
            } else if full.exists() && req.conflict_policy == ConflictPolicy::Skip {
                status = FileStatus::Skipped;
            }
            files.push(FileRec {
                id: 0,
                task_id: 0,
                position: i as i64,
                remote_id: it.id.clone(),
                drive_id: it.drive_id.clone(),
                resource_key: it.resource_key.clone(),
                name: it.name.clone(),
                remote_path: it.path.join("/"),
                local_rel,
                mime_type: it.mime_type.clone(),
                size: it.size,
                checksum: it.checksum.clone(),
                version: it.version.clone(),
                export_mime: it.export_mime.clone(),
                thumbnail: it.thumbnail.clone(),
                status,
                downloaded: 0,
                attempts: 0,
                error: None,
                restart_approved: false,
                completed_at: if status == FileStatus::Skipped { Some(now) } else { None },
                retry_at: None,
            });
        }

        let name = req
            .name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(|n| n.chars().take(120).collect::<String>())
            .unwrap_or_else(|| {
                if root.is_folder {
                    root.name.clone()
                } else {
                    items[0].name.clone()
                }
            });
        let (position, paused) = {
            let st = self.lock();
            let max = st
                .tasks
                .values()
                .map(|t| t.position)
                .fold(-1.0_f64, f64::max);
            (max + 1.0, st.settings.global_paused)
        };
        let mut task = TaskRec {
            id: 0,
            code: String::new(),
            name,
            provider: kind,
            account_id: account,
            dest_root: dest.clone(),
            volume_id,
            volume_label,
            volume_rel,
            position,
            status: if paused { TaskStatus::PausedManual } else { TaskStatus::Queued },
            error: None,
            replace_existing: req.conflict_policy == ConflictPolicy::Replace,
            created_at: now,
            completed_at: None,
            file_ids: Vec::new(),
        };
        let (task_id, code, file_ids) = self.db().insert_task(&task, &files)?;
        task.id = task_id;
        task.code = code;
        task.file_ids = file_ids.clone();
        for (f, id) in files.iter_mut().zip(file_ids) {
            f.id = id;
            f.task_id = task_id;
        }
        {
            let mut st = self.lock();
            st.order.push(task_id);
            st.tasks.insert(task_id, task);
            for f in files {
                st.files.insert(f.id, f);
            }
        }
        let view = {
            let st = self.lock();
            st.tasks
                .get(&task_id)
                .map(|t| task_view(&st, t, Instant::now()))
                .ok_or_else(|| AppError::internal("task vanished"))?
        };
        events::emit(self.sink(), events::TASK_UPSERT, &view);
        self.wake();
        Ok(view)
    }

    pub async fn storage_info(&self, path: &str, selected_bytes: u64) -> AppResult<StorageInfo> {
        let p = PathBuf::from(path.trim());
        let exists = p.is_dir();
        let canon = if exists {
            simplify_path(&p.canonicalize()?)
        } else {
            p.clone()
        };
        let vols = self.probe_volumes().await;
        let volume = find_volume(&vols, &canon).cloned();
        let projection = volume.as_ref().map(|v| {
            let st = self.lock();
            let queued: u64 = st
                .tasks
                .values()
                .filter(|t| !t.status.is_terminal() && t.volume_id == v.id)
                .flat_map(|t| t.file_ids.iter())
                .filter_map(|id| st.files.get(id))
                .map(|f| f.remaining())
                .sum();
            rate::project_storage(v.available, queued, selected_bytes, st.settings.reserve_bytes())
        });
        Ok(StorageInfo {
            path: canon.to_string_lossy().to_string(),
            exists,
            volume,
            projection,
        })
    }

    pub async fn volumes(&self) -> Vec<VolumeInfo> {
        self.probe_volumes().await
    }

    pub fn pause_task(&self, task_id: i64) -> AppResult<()> {
        let changed = {
            let mut st = self.lock();
            let t = st.tasks.get_mut(&task_id).ok_or_else(|| AppError::not_found("This task"))?;
            if t.status.is_terminal() || t.status == TaskStatus::PausedManual {
                false
            } else {
                t.status = TaskStatus::PausedManual;
                true
            }
        };
        if changed {
            self.persist_task(task_id);
            self.emit_task(task_id);
            self.wake();
        }
        Ok(())
    }

    pub fn resume_task(&self, task_id: i64) -> AppResult<()> {
        let changed_files = {
            let mut guard = self.lock();
            let st = &mut *guard;
            let t = st.tasks.get_mut(&task_id).ok_or_else(|| AppError::not_found("This task"))?;
            if matches!(t.status, TaskStatus::Completed | TaskStatus::Cancelled) {
                return Ok(());
            }
            t.status = TaskStatus::Queued;
            t.error = None;
            let mut changed = Vec::new();
            for fid in &t.file_ids {
                if let Some(f) = st.files.get_mut(fid) {
                    match f.status {
                        FileStatus::PausedManual => {
                            f.status = FileStatus::Queued;
                            changed.push(f.id);
                        }
                        FileStatus::Failed => {
                            f.status = FileStatus::Queued;
                            f.attempts = 0;
                            f.error = None;
                            f.retry_at = None;
                            changed.push(f.id);
                        }
                        _ => {}
                    }
                }
            }
            st.auth_notified.remove(&task_id);
            changed
        };
        self.persist_task(task_id);
        self.persist_files(&changed_files);
        self.emit_task(task_id);
        self.wake();
        Ok(())
    }

    pub fn rename_task(&self, task_id: i64, name: &str) -> AppResult<()> {
        let name: String = name.trim().chars().take(120).collect();
        if name.is_empty() {
            return Err(AppError::invalid("Task names can't be empty."));
        }
        {
            let mut st = self.lock();
            let t = st.tasks.get_mut(&task_id).ok_or_else(|| AppError::not_found("This task"))?;
            t.name = name;
        }
        self.persist_task(task_id);
        self.emit_task(task_id);
        Ok(())
    }

    /// Removes a finished task from the list. Downloaded files stay on disk.
    pub fn remove_task(&self, task_id: i64) -> AppResult<()> {
        {
            let mut guard = self.lock();
            let st = &mut *guard;
            let t = st.tasks.get(&task_id).ok_or_else(|| AppError::not_found("This task"))?;
            if !matches!(t.status, TaskStatus::Completed | TaskStatus::Cancelled) {
                return Err(AppError::invalid(
                    "Only completed or cancelled tasks can be removed. Cancel the task first.",
                ));
            }
            let ids = t.file_ids.clone();
            st.tasks.remove(&task_id);
            st.order.retain(|id| *id != task_id);
            for id in ids {
                st.files.remove(&id);
            }
        }
        self.db().delete_task(task_id)?;
        events::emit(self.sink(), events::TASK_REMOVED, &task_id);
        Ok(())
    }

    /// Moves a task to `to_index` in the queue; order is download priority.
    pub fn move_task(&self, task_id: i64, to_index: usize) -> AppResult<()> {
        let (order, recs) = {
            let mut guard = self.lock();
            let st = &mut *guard;
            let from = st
                .order
                .iter()
                .position(|id| *id == task_id)
                .ok_or_else(|| AppError::not_found("This task"))?;
            let id = st.order.remove(from);
            let to = to_index.min(st.order.len());
            st.order.insert(to, id);
            let mut recs = Vec::new();
            for (i, tid) in st.order.iter().enumerate() {
                if let Some(t) = st.tasks.get_mut(tid) {
                    t.position = i as f64;
                    recs.push(t.clone());
                }
            }
            (st.order.clone(), recs)
        };
        self.db().save_tasks(&recs)?;
        events::emit(self.sink(), events::TASK_ORDER, &order);
        self.wake();
        Ok(())
    }

    pub fn pause_all(&self) -> AppResult<()> {
        let changed: Vec<i64> = {
            let mut st = self.lock();
            st.settings.global_paused = true;
            let mut changed = Vec::new();
            for t in st.tasks.values_mut() {
                if !t.status.is_terminal() && t.status != TaskStatus::PausedManual {
                    t.status = TaskStatus::PausedManual;
                    changed.push(t.id);
                }
            }
            changed
        };
        self.save_settings();
        for id in &changed {
            self.persist_task(*id);
            self.emit_task(*id);
        }
        self.wake();
        Ok(())
    }

    pub fn resume_all(&self) -> AppResult<()> {
        let (tasks, files): (Vec<i64>, Vec<i64>) = {
            let mut guard = self.lock();
            let st = &mut *guard;
            st.settings.global_paused = false;
            let mut tasks = Vec::new();
            let mut files = Vec::new();
            for t in st.tasks.values_mut() {
                if t.status == TaskStatus::PausedManual {
                    t.status = TaskStatus::Queued;
                    tasks.push(t.id);
                    for fid in &t.file_ids {
                        if let Some(f) = st.files.get_mut(fid) {
                            if f.status == FileStatus::PausedManual {
                                f.status = FileStatus::Queued;
                                files.push(f.id);
                            }
                        }
                    }
                }
            }
            (tasks, files)
        };
        self.save_settings();
        self.persist_files(&files);
        for id in &tasks {
            self.persist_task(*id);
            self.emit_task(*id);
        }
        self.wake();
        Ok(())
    }

    fn file_task(&self, file_id: i64) -> AppResult<i64> {
        self.lock()
            .files
            .get(&file_id)
            .map(|f| f.task_id)
            .ok_or_else(|| AppError::not_found("This file"))
    }

    pub fn pause_file(&self, file_id: i64) -> AppResult<()> {
        let task_id = self.file_task(file_id)?;
        let changed = {
            let mut st = self.lock();
            match st.files.get_mut(&file_id) {
                Some(f) if f.status.is_pending() => {
                    f.status = FileStatus::PausedManual;
                    f.retry_at = None;
                    true
                }
                _ => false,
            }
        };
        if changed {
            self.persist_files(&[file_id]);
            self.emit_task(task_id);
            self.wake();
        }
        Ok(())
    }

    pub fn resume_file(&self, file_id: i64) -> AppResult<()> {
        let task_id = self.file_task(file_id)?;
        let task_changed = {
            let mut guard = self.lock();
            let st = &mut *guard;
            if let Some(f) = st.files.get_mut(&file_id) {
                if f.status == FileStatus::PausedManual {
                    f.status = FileStatus::Queued;
                }
            }
            match st.tasks.get_mut(&task_id) {
                Some(t) if t.status == TaskStatus::PausedManual => {
                    t.status = TaskStatus::Queued;
                    true
                }
                _ => false,
            }
        };
        self.persist_files(&[file_id]);
        if task_changed {
            self.persist_task(task_id);
        }
        self.emit_task(task_id);
        self.wake();
        Ok(())
    }

    pub fn retry_file(&self, file_id: i64) -> AppResult<()> {
        let task_id = self.file_task(file_id)?;
        {
            let mut guard = self.lock();
            let st = &mut *guard;
            if let Some(f) = st.files.get_mut(&file_id) {
                if f.status == FileStatus::Failed {
                    f.status = FileStatus::Queued;
                    f.attempts = 0;
                    f.error = None;
                    f.retry_at = None;
                }
            }
            if let Some(t) = st.tasks.get_mut(&task_id) {
                if matches!(t.status, TaskStatus::Failed | TaskStatus::PausedManual) {
                    t.status = TaskStatus::Queued;
                    t.error = None;
                }
            }
            st.auth_notified.remove(&task_id);
        }
        self.persist_files(&[file_id]);
        self.persist_task(task_id);
        self.emit_task(task_id);
        self.wake();
        Ok(())
    }

    /// The user allowed a file that can't be resumed to restart from zero.
    pub async fn approve_restart(&self, file_id: i64) -> AppResult<()> {
        let task_id = self.file_task(file_id)?;
        let needs = self
            .lock()
            .files
            .get(&file_id)
            .map(|f| f.status == FileStatus::NeedsPermission)
            .unwrap_or(false);
        if !needs {
            return Ok(());
        }
        if let CleanupReport::Kept(reason) = self.cleanup_file(file_id).await {
            return Err(AppError::new("cleanup", format!("Couldn't remove the old partial file: {reason}")));
        }
        {
            let mut guard = self.lock();
            let st = &mut *guard;
            if let Some(f) = st.files.get_mut(&file_id) {
                f.status = FileStatus::Queued;
                f.downloaded = 0;
                f.restart_approved = true;
                f.version = None;
                f.error = None;
                f.attempts = 0;
            }
            if let Some(t) = st.tasks.get_mut(&task_id) {
                if t.status == TaskStatus::PausedManual {
                    t.status = TaskStatus::Queued;
                }
            }
        }
        self.persist_files(&[file_id]);
        self.persist_task(task_id);
        self.emit_task(task_id);
        self.wake();
        Ok(())
    }

    /// Cancels one file: stops it, waits for its file handle to close, then
    /// deletes only its own partial file. Other files keep downloading.
    pub async fn cancel_file(&self, file_id: i64) -> AppResult<()> {
        let task_id = self.file_task(file_id)?;
        let done = {
            let mut guard = self.lock();
            let st = &mut *guard;
            let f = st.files.get_mut(&file_id).ok_or_else(|| AppError::not_found("This file"))?;
            if matches!(f.status, FileStatus::Completed | FileStatus::Cancelled | FileStatus::Skipped) {
                return Ok(());
            }
            f.status = FileStatus::Cancelled;
            f.retry_at = None;
            f.error = None;
            st.workers.get(&file_id).map(|w| {
                let _ = w.stop.send(Some(StopReason::Cancel));
                w.done.clone()
            })
        };
        if let Some(mut rx) = done {
            wait_done(&mut rx).await;
        }
        let (status, name, label) = {
            let st = self.lock();
            let f = st.files.get(&file_id);
            (
                f.map(|f| f.status),
                f.map(|f| f.name.clone()).unwrap_or_default(),
                st.tasks.get(&task_id).map(|t| t.volume_label.clone()).unwrap_or_default(),
            )
        };
        if status == Some(FileStatus::Completed) {
            // It finished before the cancel landed; completed files are kept.
            self.emit_task(task_id);
            return Ok(());
        }
        let report = self.cleanup_file(file_id).await;
        self.persist_files(&[file_id]);
        let finalized = {
            let mut guard = self.lock();
            finalize_task_locked(&mut guard, task_id)
        };
        if let Some((rec, toasts)) = finalized {
            let _ = self.db().save_task(&rec);
            for t in toasts {
                if t.kind != "task_completed" {
                    self.toast(t);
                }
            }
        }
        self.emit_task(task_id);
        self.toast(match report {
            CleanupReport::Pending => Toast::new(
                "cleanup_pending",
                Level::Warning,
                "Cleanup pending",
                format!("{name} was cancelled. Its partial file will be deleted when {label} is reconnected."),
            )
            .native(),
            CleanupReport::Kept(reason) => Toast::new(
                "cleanup_refused",
                Level::Error,
                "Partial file kept",
                format!("{name} was cancelled, but its partial file wasn't deleted: {reason}"),
            ),
            _ => Toast::new(
                "file_cancelled",
                Level::Info,
                "Download cancelled",
                format!("{name} was cancelled and its partial local file was deleted. The cloud file is unaffected."),
            ),
        });
        self.wake();
        Ok(())
    }

    /// Cancels a whole task: stops its transfers, removes its queued files,
    /// waits for file handles to close, then deletes its incomplete local
    /// files. Completed files and cloud files are never touched.
    pub async fn cancel_task(&self, task_id: i64) -> AppResult<()> {
        let (receivers, targets) = {
            let mut guard = self.lock();
            let st = &mut *guard;
            let t = st.tasks.get_mut(&task_id).ok_or_else(|| AppError::not_found("This task"))?;
            if matches!(t.status, TaskStatus::Completed | TaskStatus::Cancelled) {
                return Ok(());
            }
            t.status = TaskStatus::Cancelled;
            t.completed_at = Some(now_millis());
            t.error = None;
            let ids = t.file_ids.clone();
            let mut receivers = Vec::new();
            let mut targets = Vec::new();
            for fid in &ids {
                if let Some(f) = st.files.get_mut(fid) {
                    if !matches!(f.status, FileStatus::Completed | FileStatus::Cancelled | FileStatus::Skipped) {
                        f.status = FileStatus::Cancelled;
                        f.retry_at = None;
                        f.error = None;
                        targets.push(*fid);
                    }
                }
                if let Some(w) = st.workers.get(fid) {
                    let _ = w.stop.send(Some(StopReason::Cancel));
                    receivers.push(w.done.clone());
                }
            }
            (receivers, targets)
        };
        for mut rx in receivers {
            wait_done(&mut rx).await;
        }

        let mut pending = 0usize;
        let mut kept = 0usize;
        for fid in &targets {
            let completed = self
                .lock()
                .files
                .get(fid)
                .map(|f| f.status == FileStatus::Completed)
                .unwrap_or(false);
            if completed {
                continue;
            }
            match self.cleanup_file(*fid).await {
                CleanupReport::Pending => pending += 1,
                CleanupReport::Kept(_) => kept += 1,
                _ => {}
            }
        }

        let (dest_root, present, code, name, label) = {
            let st = self.lock();
            match st.tasks.get(&task_id) {
                Some(t) => (
                    t.dest_root.clone(),
                    volume_present(&st, t),
                    t.code.clone(),
                    t.name.clone(),
                    t.volume_label.clone(),
                ),
                None => (PathBuf::new(), false, String::new(), String::new(), String::new()),
            }
        };
        if present && pending == 0 {
            if let Ok(dirs) = self.db().created_dirs(task_id) {
                let root = dest_root.clone();
                let _ = tokio::task::spawn_blocking(move || cleanup::remove_created_dirs(&root, &dirs)).await;
                let _ = self.db().clear_created_dirs(task_id);
            }
        }

        self.persist_files(&targets);
        self.persist_task(task_id);
        self.emit_task(task_id);
        let message = if pending > 0 {
            format!(
                "{code} · {name} was cancelled. {pending} partial file(s) will be deleted when {label} is reconnected."
            )
        } else if kept > 0 {
            format!("{code} · {name} was cancelled, but {kept} partial file(s) couldn't be deleted safely and were kept.")
        } else {
            format!("{code} · {name}: incomplete local downloads were deleted. Completed files and cloud files weren't affected.")
        };
        self.toast(
            Toast::new(
                if pending > 0 { "cleanup_pending" } else { "task_cancelled" },
                if pending > 0 || kept > 0 { Level::Warning } else { Level::Info },
                "Task cancelled",
                message,
            )
            .native(),
        );
        self.wake();
        Ok(())
    }

    /// The path to show in Finder/Explorer for a task or file.
    pub fn reveal_path(&self, task_id: i64, file_id: Option<i64>) -> AppResult<PathBuf> {
        let st = self.lock();
        let t = st.tasks.get(&task_id).ok_or_else(|| AppError::not_found("This task"))?;
        if let Some(fid) = file_id {
            if let Some(f) = st.files.get(&fid) {
                let p = t.dest_root.join(&f.local_rel);
                if p.exists() {
                    return Ok(p);
                }
                let part = t.dest_root.join(fsutil::part_path_for(&f.local_rel));
                if part.exists() {
                    return Ok(part);
                }
            }
        }
        Ok(t.dest_root.clone())
    }
}

impl FileJobInfo {
    /// The destination folder and its parent are both missing: the drive is
    /// probably gone (e.g. /Volumes/SSD/Projects with SSD unplugged). Never
    /// create folders in that case, or they would land on the system drive.
    fn destination_unreachable(&self) -> bool {
        !self.dest_root.exists() && !self.dest_root.parent().map_or(false, |p| p.exists())
    }
}

fn collect_progress(st: &mut State, elapsed: Duration, persist: bool) -> (Option<ProgressEvent>, Vec<(i64, u64)>) {
    if st.progress.is_empty() {
        return (None, Vec::new());
    }
    let mut files_out = Vec::with_capacity(st.progress.len());
    let mut per_task: HashMap<i64, f64> = HashMap::new();
    let mut persist_v = Vec::new();
    for (fid, prog) in st.progress.iter() {
        let bytes = prog.downloaded();
        let Some(f) = st.files.get_mut(fid) else { continue };
        f.downloaded = bytes;
        let meter = st.meters.entry(*fid).or_insert_with(|| SpeedMeter::new(bytes));
        let speed = meter.sample(bytes, elapsed);
        let total = f.size.or_else(|| prog.total());
        let eta = total.and_then(|t| rate::eta_seconds(t.saturating_sub(bytes), speed));
        files_out.push(FileProgressView {
            id: *fid,
            task_id: f.task_id,
            downloaded: bytes,
            total,
            speed,
            eta,
            verifying: prog.verifying(),
        });
        *per_task.entry(f.task_id).or_insert(0.0) += speed;
        if persist {
            persist_v.push((*fid, bytes));
        }
    }
    let mut tasks_out = Vec::with_capacity(per_task.len());
    for (tid, speed) in per_task {
        let Some(t) = st.tasks.get(&tid) else { continue };
        let tot = totals(t.file_ids.iter().filter_map(|id| st.files.get(id)));
        let remaining = tot.total_bytes.saturating_sub(tot.downloaded_bytes);
        tasks_out.push(TaskProgressView {
            id: tid,
            downloaded: tot.downloaded_bytes,
            total: tot.total_bytes,
            size_known: tot.size_known,
            speed,
            eta: if tot.size_known {
                rate::eta_seconds(remaining, speed)
            } else {
                None
            },
            active_files: tot.active_files,
            completed_files: tot.completed_files,
        });
    }
    (
        Some(ProgressEvent {
            tasks: tasks_out,
            files: files_out,
        }),
        persist_v,
    )
}
