//! Downloaderr — desktop download manager for Google Drive and OneDrive.

pub mod auth;
pub mod commands;
pub mod db;
pub mod domain;
pub mod engine;
pub mod error;
pub mod events;
pub mod model;
pub mod network;
pub mod providers;
pub mod settings;
pub mod storage;

use std::sync::Arc;
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;

use auth::secrets::{KeyringStore, SecretStore};
use auth::{AuthManager, OAuthCredentials};
use commands::AppState;
use db::Database;
use engine::{Engine, EngineDeps, EngineTimings};
use events::EventSink;
use network::HttpNetworkProbe;
use providers::google::GoogleDrive;
use providers::onedrive::OneDrive;
use providers::CloudProvider;
use storage::SystemVolumes;

/// Forwards engine events to the webview and to native notifications.
pub struct TauriSink {
    app: AppHandle,
}

impl TauriSink {
    pub fn new(app: AppHandle) -> Self {
        TauriSink { app }
    }
}

impl EventSink for TauriSink {
    fn emit_json(&self, event: &str, payload: serde_json::Value) {
        if let Err(e) = self.app.emit(event, payload) {
            crate::dlog!("emit {event} failed: {e}");
        }
    }

    fn native_notification(&self, title: &str, body: &str) {
        let _ = self.app.notification().builder().title(title).body(body).show();
    }
}

pub fn build_http_client() -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(concat!("Downloaderr/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(20))
        .pool_idle_timeout(Duration::from_secs(90))
        .build()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&data_dir)?;
            let db = Arc::new(Database::open(&data_dir.join("downloaderr.sqlite3"))?);
            let http = build_http_client()?;
            let creds = OAuthCredentials::load(&data_dir);
            let secrets: Arc<dyn SecretStore> = Arc::new(KeyringStore::new());
            let auth = Arc::new(
                AuthManager::new(http.clone(), db.clone(), secrets, creds).with_data_dir(data_dir.clone()),
            );
            let providers: Vec<Arc<dyn CloudProvider>> = vec![
                Arc::new(GoogleDrive::with_key_slot(http.clone(), auth.google_api_key_slot())),
                Arc::new(OneDrive::new(http.clone())),
            ];
            let engine = Engine::new(
                EngineDeps {
                    db,
                    http: http.clone(),
                    providers,
                    tokens: auth.clone(),
                    sink: Arc::new(TauriSink::new(app.handle().clone())),
                    volumes: Arc::new(SystemVolumes::new()),
                    network: Arc::new(HttpNetworkProbe::new(http)),
                },
                EngineTimings::default(),
            )?;
            let background = engine.clone();
            tauri::async_runtime::spawn(async move {
                background.start().await;
            });
            app.manage(AppState { engine, auth });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_snapshot,
            commands::analyse_link,
            commands::list_folder,
            commands::scan_folder,
            commands::check_conflicts,
            commands::add_task,
            commands::storage_info,
            commands::list_volumes,
            commands::pause_task,
            commands::resume_task,
            commands::cancel_task,
            commands::rename_task,
            commands::remove_task,
            commands::move_task,
            commands::pause_file,
            commands::resume_file,
            commands::cancel_file,
            commands::retry_file,
            commands::approve_restart,
            commands::pause_all,
            commands::resume_all,
            commands::update_settings,
            commands::list_accounts,
            commands::credential_status,
            commands::credential_setup,
            commands::save_credentials,
            commands::open_help,
            commands::connect_account,
            commands::disconnect_account,
            commands::reveal,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Downloaderr");
}
