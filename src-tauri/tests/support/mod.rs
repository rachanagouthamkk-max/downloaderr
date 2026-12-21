//! Test doubles: a local HTTP server with range support and fault injection,
//! a fake cloud provider, fake drives, a fake network and an event recorder.

#![allow(dead_code)]

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use downloaderr_lib::auth::TokenSource;
use downloaderr_lib::db::Database;
use downloaderr_lib::domain::links::LinkTarget;
use downloaderr_lib::domain::status::ProviderKind;
use downloaderr_lib::domain::volume::DriveKind;
use downloaderr_lib::engine::{Engine, EngineDeps, EngineTimings};
use downloaderr_lib::events::EventSink;
use downloaderr_lib::network::{NetworkProbe, NetworkState};
use downloaderr_lib::providers::{CloudProvider, Creds, DownloadSource, Page, ProviderError, RemoteItem, RemoteRef};
use downloaderr_lib::storage::{VolumeInfo, VolumeProbe};

// ---- temp dirs ---------------------------------------------------------------

pub struct TempDir {
    pub path: PathBuf,
}

impl TempDir {
    pub fn new(tag: &str) -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "downloaderr-test-{tag}-{}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&p).unwrap();
        TempDir {
            path: p.canonicalize().unwrap(),
        }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

pub fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| ((i as u64 * 31 + seed as u64) % 251) as u8).collect()
}

// ---- HTTP server ---------------------------------------------------------------

#[derive(Clone)]
pub struct Served {
    pub data: Arc<Vec<u8>>,
    pub chunk: usize,
    pub delay: Duration,
    /// Drop the connection after this many body bytes (once).
    pub drop_after: Option<usize>,
    /// Pretend the server doesn't support Range requests.
    pub ignore_range: bool,
    /// Answer the next request with this status (once).
    pub status_once: Option<u16>,
}

impl Served {
    pub fn fast(data: Vec<u8>) -> Self {
        Served {
            data: Arc::new(data),
            chunk: 64 * 1024,
            delay: Duration::ZERO,
            drop_after: None,
            ignore_range: false,
            status_once: None,
        }
    }

    pub fn slow(data: Vec<u8>) -> Self {
        Served {
            data: Arc::new(data),
            chunk: 16 * 1024,
            delay: Duration::from_millis(8),
            drop_after: None,
            ignore_range: false,
            status_once: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Hit {
    pub method: String,
    pub path: String,
    pub range: Option<String>,
}

pub struct TestServer {
    pub addr: SocketAddr,
    files: Arc<Mutex<HashMap<String, Served>>>,
    pub hits: Arc<Mutex<Vec<Hit>>>,
}

impl TestServer {
    pub async fn start() -> Arc<TestServer> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let files: Arc<Mutex<HashMap<String, Served>>> = Arc::new(Mutex::new(HashMap::new()));
        let hits: Arc<Mutex<Vec<Hit>>> = Arc::new(Mutex::new(Vec::new()));
        let f2 = files.clone();
        let h2 = hits.clone();
        tokio::spawn(async move {
            loop {
                let Ok((sock, _)) = listener.accept().await else { continue };
                let f = f2.clone();
                let h = h2.clone();
                tokio::spawn(async move {
                    let _ = handle(sock, f, h).await;
                });
            }
        });
        Arc::new(TestServer { addr, files, hits })
    }

    pub fn serve(&self, path: &str, s: Served) {
        self.files.lock().unwrap().insert(path.to_string(), s);
    }

    pub fn update(&self, path: &str, f: impl FnOnce(&mut Served)) {
        if let Some(s) = self.files.lock().unwrap().get_mut(path) {
            f(s);
        }
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.addr, path)
    }

    pub fn hits_for(&self, path: &str) -> Vec<Hit> {
        self.hits
            .lock()
            .unwrap()
            .iter()
            .filter(|h| h.path == path)
            .cloned()
            .collect()
    }

    pub fn all_hits(&self) -> Vec<Hit> {
        self.hits.lock().unwrap().clone()
    }
}

async fn handle(
    mut sock: TcpStream,
    files: Arc<Mutex<HashMap<String, Served>>>,
    hits: Arc<Mutex<Vec<Hit>>>,
) -> std::io::Result<()> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    loop {
        let n = sock.read(&mut tmp).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&tmp[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    let text = String::from_utf8_lossy(&buf).to_string();
    let mut lines = text.split("\r\n");
    let first = lines.next().unwrap_or_default();
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();
    let mut range = None;
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            if k.trim().eq_ignore_ascii_case("range") {
                range = Some(v.trim().to_string());
            }
        }
    }
    hits.lock().unwrap().push(Hit {
        method: method.clone(),
        path: path.clone(),
        range: range.clone(),
    });

    let served = {
        let mut map = files.lock().unwrap();
        match map.get_mut(&path) {
            Some(s) => {
                let snap = s.clone();
                s.drop_after = None;
                s.status_once = None;
                Some(snap)
            }
            None => None,
        }
    };
    let Some(served) = served else {
        sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await?;
        return Ok(());
    };
    if let Some(code) = served.status_once {
        let head = format!("HTTP/1.1 {code} Test\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        sock.write_all(head.as_bytes()).await?;
        return Ok(());
    }
    let total = served.data.len();
    let start = match (&range, served.ignore_range) {
        (Some(r), false) => r
            .strip_prefix("bytes=")
            .and_then(|r| r.split('-').next())
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0),
        _ => 0,
    };
    let partial = range.is_some() && !served.ignore_range;
    if partial && start >= total && total > 0 {
        let head = format!(
            "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        sock.write_all(head.as_bytes()).await?;
        return Ok(());
    }
    let body = &served.data[start..];
    let head = if partial {
        format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{}/{total}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
            body.len(),
            total.saturating_sub(1)
        )
    } else {
        format!("HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n")
    };
    sock.write_all(head.as_bytes()).await?;
    let limit = served.drop_after.unwrap_or(usize::MAX).min(body.len());
    let mut sent = 0;
    while sent < limit {
        let end = (sent + served.chunk).min(limit);
        sock.write_all(&body[sent..end]).await?;
        sent = end;
        if !served.delay.is_zero() {
            tokio::time::sleep(served.delay).await;
        }
    }
    sock.flush().await?;
    // Dropping the socket closes the connection (early when drop_after hit).
    Ok(())
}

// ---- fake provider ---------------------------------------------------------------

#[derive(Clone)]
pub struct FakeFile {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub version: String,
}

pub struct FakeProvider {
    pub server: Arc<TestServer>,
    pub root_name: String,
    pub files: Mutex<Vec<FakeFile>>,
    pub resolve_calls: AtomicUsize,
}

impl FakeProvider {
    pub fn set_version(&self, id: &str, version: &str) {
        for f in self.files.lock().unwrap().iter_mut() {
            if f.id == id {
                f.version = version.to_string();
            }
        }
    }

    fn item(&self, f: &FakeFile) -> RemoteItem {
        RemoteItem {
            id: f.id.clone(),
            drive_id: None,
            resource_key: None,
            name: f.name.clone(),
            is_folder: false,
            mime_type: Some("video/quicktime".into()),
            size: Some(f.size),
            path: vec![self.root_name.clone()],
            parent_id: Some("root".into()),
            thumbnail: None,
            checksum: None,
            version: Some(f.version.clone()),
            export_mime: None,
            downloadable: true,
            note: None,
            modified: None,
            child_count: None,
        }
    }
}

#[async_trait]
impl CloudProvider for FakeProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Google
    }

    fn supports_anonymous(&self) -> bool {
        true
    }

    async fn resolve(&self, _target: &LinkTarget, _creds: &Creds) -> Result<RemoteItem, ProviderError> {
        Ok(RemoteItem {
            id: "root".into(),
            drive_id: None,
            resource_key: None,
            name: self.root_name.clone(),
            is_folder: true,
            mime_type: None,
            size: None,
            path: vec![],
            parent_id: None,
            thumbnail: None,
            checksum: None,
            version: None,
            export_mime: None,
            downloadable: false,
            note: None,
            modified: None,
            child_count: None,
        })
    }

    async fn list_children(&self, folder: &RemoteItem, _page: Option<&str>, _creds: &Creds) -> Result<Page, ProviderError> {
        if folder.id != "root" {
            return Ok(Page {
                items: vec![],
                next_page_token: None,
            });
        }
        let items = self.files.lock().unwrap().iter().map(|f| self.item(f)).collect();
        Ok(Page {
            items,
            next_page_token: None,
        })
    }

    async fn download_source(&self, file: &RemoteRef, _creds: &Creds) -> Result<DownloadSource, ProviderError> {
        self.resolve_calls.fetch_add(1, Ordering::SeqCst);
        let f = self
            .files
            .lock()
            .unwrap()
            .iter()
            .find(|f| f.id == file.id)
            .cloned()
            .ok_or(ProviderError::NotFound)?;
        Ok(DownloadSource {
            url: self.server.url(&format!("/files/{}", f.id)),
            headers: vec![],
            size: Some(f.size),
            version: Some(f.version.clone()),
            supports_range: true,
        })
    }
}

// ---- fakes for tokens, drives, network, events ----------------------------------

pub struct NoAccounts;

#[async_trait]
impl TokenSource for NoAccounts {
    fn account_ids(&self, _provider: ProviderKind) -> Vec<String> {
        vec![]
    }
    async fn access_token(&self, _account_id: &str, _force: bool) -> Result<String, ProviderError> {
        Err(ProviderError::AuthRequired)
    }
}

pub struct FakeVolumes {
    pub mount: PathBuf,
    pub connected: AtomicBool,
    pub available: AtomicU64,
}

impl VolumeProbe for FakeVolumes {
    fn volumes(&self) -> Vec<VolumeInfo> {
        if !self.connected.load(Ordering::SeqCst) {
            return vec![];
        }
        vec![VolumeInfo {
            id: "vol-test".into(),
            label: "Test SSD".into(),
            mount_point: self.mount.clone(),
            total: 1 << 40,
            available: self.available.load(Ordering::SeqCst),
            kind: DriveKind::ExternalSsd,
            kind_label: "External SSD".into(),
        }]
    }
}

pub struct FakeNetwork {
    pub online: AtomicBool,
}

#[async_trait]
impl NetworkProbe for FakeNetwork {
    async fn check(&self) -> NetworkState {
        let online = self.online.load(Ordering::SeqCst);
        NetworkState {
            online,
            google: online,
            onedrive: online,
            checked: true,
        }
    }
}

#[derive(Default)]
pub struct RecordingSink {
    pub events: Mutex<Vec<(String, serde_json::Value)>>,
    pub native: Mutex<Vec<String>>,
}

impl RecordingSink {
    pub fn toast_kinds(&self) -> Vec<String> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|(e, _)| e == "toast")
            .filter_map(|(_, v)| v.get("kind").and_then(|k| k.as_str()).map(|s| s.to_string()))
            .collect()
    }
}

impl EventSink for RecordingSink {
    fn emit_json(&self, event: &str, payload: serde_json::Value) {
        self.events.lock().unwrap().push((event.to_string(), payload));
    }
    fn native_notification(&self, title: &str, _body: &str) {
        self.native.lock().unwrap().push(title.to_string());
    }
}

// ---- harness ---------------------------------------------------------------------

pub struct Harness {
    pub engine: Engine,
    pub server: Arc<TestServer>,
    pub provider: Arc<FakeProvider>,
    pub volumes: Arc<FakeVolumes>,
    pub network: Arc<FakeNetwork>,
    pub sink: Arc<RecordingSink>,
    pub dest: PathBuf,
    pub tmp: TempDir,
}

pub const LINK: &str = "https://drive.google.com/drive/folders/1TestFolderTestFolder";

pub fn fast_timings() -> EngineTimings {
    EngineTimings {
        reconcile: Duration::from_millis(40),
        progress: Duration::from_millis(40),
        storage: Duration::from_millis(40),
        network_online: Duration::from_millis(40),
        network_offline: Duration::from_millis(40),
        network_retry_delay: Duration::from_millis(60),
    }
}

/// `files`: (id, data, slow?)
pub async fn harness(tag: &str, files: Vec<(&str, Vec<u8>, bool)>) -> Harness {
    let tmp = TempDir::new(tag);
    let dest = tmp.path.join("dest");
    std::fs::create_dir_all(&dest).unwrap();
    let server = TestServer::start().await;
    let mut fakes = Vec::new();
    for (id, data, slow) in files {
        fakes.push(FakeFile {
            id: id.to_string(),
            name: format!("{id}.MOV"),
            size: data.len() as u64,
            version: "v1".into(),
        });
        server.serve(
            &format!("/files/{id}"),
            if slow { Served::slow(data) } else { Served::fast(data) },
        );
    }
    let provider = Arc::new(FakeProvider {
        server: server.clone(),
        root_name: "Shoot".into(),
        files: Mutex::new(fakes),
        resolve_calls: AtomicUsize::new(0),
    });
    let volumes = Arc::new(FakeVolumes {
        mount: tmp.path.clone(),
        connected: AtomicBool::new(true),
        available: AtomicU64::new(500 * 1024 * 1024 * 1024),
    });
    let network = Arc::new(FakeNetwork {
        online: AtomicBool::new(true),
    });
    let sink = Arc::new(RecordingSink::default());
    let db = Arc::new(Database::open(&tmp.path.join("test.sqlite3")).unwrap());
    let engine = Engine::new(
        EngineDeps {
            db,
            http: downloaderr_lib::build_http_client().unwrap(),
            providers: vec![provider.clone() as Arc<dyn CloudProvider>],
            tokens: Arc::new(NoAccounts),
            sink: sink.clone(),
            volumes: volumes.clone(),
            network: network.clone(),
        },
        fast_timings(),
    )
    .unwrap();
    // Keep the drive reserve out of the way unless a test sets it.
    let mut s = engine.settings();
    s.reserve_mib = 0;
    s.retry_attempts = 5;
    engine.update_settings(s).unwrap();
    engine.start().await;
    Harness {
        engine,
        server,
        provider,
        volumes,
        network,
        sink,
        dest,
        tmp,
    }
}

impl Harness {
    /// Analyses the test link and queues the given file ids as one task.
    pub async fn add(&self, ids: &[&str]) -> i64 {
        let analysis = self.engine.analyse_link(LINK).await.unwrap();
        let view = self
            .engine
            .add_task(downloaderr_lib::engine::AddTaskRequest {
                session_id: analysis.session_id,
                file_ids: ids.iter().map(|s| s.to_string()).collect(),
                destination: self.dest.to_string_lossy().to_string(),
                conflict_policy: downloaderr_lib::model::ConflictPolicy::Rename,
                name: None,
            })
            .await
            .unwrap();
        view.id
    }

    pub fn task(&self, id: i64) -> downloaderr_lib::model::TaskView {
        self.engine
            .snapshot()
            .tasks
            .into_iter()
            .find(|t| t.id == id)
            .expect("task exists")
    }

    pub fn file(&self, task_id: i64, remote_name: &str) -> downloaderr_lib::model::FileView {
        self.task(task_id)
            .files
            .into_iter()
            .find(|f| f.name == remote_name)
            .expect("file exists")
    }

    pub fn final_path(&self, id: &str) -> PathBuf {
        self.dest.join("Shoot").join(format!("{id}.MOV"))
    }

    pub fn part_path(&self, id: &str) -> PathBuf {
        self.dest.join("Shoot").join(format!("{id}.MOV.downloaderr-part"))
    }
}

pub async fn wait_until(what: &str, timeout: Duration, mut cond: impl FnMut() -> bool) {
    let start = Instant::now();
    while !cond() {
        if start.elapsed() > timeout {
            panic!("timed out waiting for: {what}");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

pub fn file_len(p: &Path) -> u64 {
    std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)
}
