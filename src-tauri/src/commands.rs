//! Tauri commands: the typed API the React UI calls with `invoke`.

use std::sync::Arc;

use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::auth::{AuthManager, CredentialSetup, CredentialStatus, CredentialsInput};
use crate::domain::status::ProviderKind;
use crate::engine::{AddTaskRequest, ConflictView, Engine, LinkAnalysis, Snapshot, StorageInfo};
use crate::error::{AppError, AppResult};
use crate::events;
use crate::model::{Account, TaskView};
use crate::providers::{Page, RemoteItem};
use crate::settings::Settings;
use crate::storage::VolumeInfo;

pub struct AppState {
    pub engine: Engine,
    pub auth: Arc<AuthManager>,
}

fn provider_from(s: &str) -> AppResult<ProviderKind> {
    ProviderKind::parse(s).ok_or_else(|| AppError::invalid("Unknown provider."))
}

#[tauri::command]
pub async fn get_snapshot(state: State<'_, AppState>) -> AppResult<Snapshot> {
    Ok(state.engine.snapshot())
}

#[tauri::command]
pub async fn analyse_link(state: State<'_, AppState>, link: String) -> AppResult<LinkAnalysis> {
    state.engine.analyse_link(&link).await
}

#[tauri::command]
pub async fn list_folder(
    state: State<'_, AppState>,
    session_id: String,
    folder_id: String,
    page_token: Option<String>,
) -> AppResult<Page> {
    state.engine.list_folder(&session_id, &folder_id, page_token).await
}

#[tauri::command]
pub async fn scan_folder(state: State<'_, AppState>, session_id: String, folder_id: String) -> AppResult<Vec<RemoteItem>> {
    state.engine.scan_folder(&session_id, &folder_id).await
}

#[tauri::command]
pub async fn check_conflicts(
    state: State<'_, AppState>,
    session_id: String,
    file_ids: Vec<String>,
    destination: String,
) -> AppResult<Vec<ConflictView>> {
    state.engine.check_conflicts(&session_id, &file_ids, &destination)
}

#[tauri::command]
pub async fn add_task(state: State<'_, AppState>, request: AddTaskRequest) -> AppResult<TaskView> {
    state.engine.add_task(request).await
}

#[tauri::command]
pub async fn storage_info(state: State<'_, AppState>, path: String, selected_bytes: u64) -> AppResult<StorageInfo> {
    state.engine.storage_info(&path, selected_bytes).await
}

#[tauri::command]
pub async fn list_volumes(state: State<'_, AppState>) -> AppResult<Vec<VolumeInfo>> {
    Ok(state.engine.volumes().await)
}

#[tauri::command]
pub async fn pause_task(state: State<'_, AppState>, task_id: i64) -> AppResult<()> {
    state.engine.pause_task(task_id)
}

#[tauri::command]
pub async fn resume_task(state: State<'_, AppState>, task_id: i64) -> AppResult<()> {
    state.engine.resume_task(task_id)
}

#[tauri::command]
pub async fn cancel_task(state: State<'_, AppState>, task_id: i64) -> AppResult<()> {
    state.engine.cancel_task(task_id).await
}

#[tauri::command]
pub async fn rename_task(state: State<'_, AppState>, task_id: i64, name: String) -> AppResult<()> {
    state.engine.rename_task(task_id, &name)
}

#[tauri::command]
pub async fn remove_task(state: State<'_, AppState>, task_id: i64) -> AppResult<()> {
    state.engine.remove_task(task_id)
}

#[tauri::command]
pub async fn move_task(state: State<'_, AppState>, task_id: i64, to_index: usize) -> AppResult<()> {
    state.engine.move_task(task_id, to_index)
}

#[tauri::command]
pub async fn pause_file(state: State<'_, AppState>, file_id: i64) -> AppResult<()> {
    state.engine.pause_file(file_id)
}

#[tauri::command]
pub async fn resume_file(state: State<'_, AppState>, file_id: i64) -> AppResult<()> {
    state.engine.resume_file(file_id)
}

#[tauri::command]
pub async fn cancel_file(state: State<'_, AppState>, file_id: i64) -> AppResult<()> {
    state.engine.cancel_file(file_id).await
}

#[tauri::command]
pub async fn retry_file(state: State<'_, AppState>, file_id: i64) -> AppResult<()> {
    state.engine.retry_file(file_id)
}

#[tauri::command]
pub async fn approve_restart(state: State<'_, AppState>, file_id: i64) -> AppResult<()> {
    state.engine.approve_restart(file_id).await
}

#[tauri::command]
pub async fn pause_all(state: State<'_, AppState>) -> AppResult<()> {
    state.engine.pause_all()
}

#[tauri::command]
pub async fn resume_all(state: State<'_, AppState>) -> AppResult<()> {
    state.engine.resume_all()
}

#[tauri::command]
pub async fn update_settings(state: State<'_, AppState>, settings: Settings) -> AppResult<Settings> {
    state.engine.update_settings(settings)
}

#[tauri::command]
pub async fn list_accounts(state: State<'_, AppState>) -> AppResult<Vec<Account>> {
    state.auth.accounts()
}

#[tauri::command]
pub async fn credential_status(state: State<'_, AppState>) -> AppResult<CredentialStatus> {
    Ok(state.auth.credential_status())
}

#[tauri::command]
pub async fn credential_setup(state: State<'_, AppState>) -> AppResult<CredentialSetup> {
    Ok(state.auth.credential_setup())
}

#[tauri::command]
pub async fn save_credentials(
    state: State<'_, AppState>,
    credentials: CredentialsInput,
) -> AppResult<CredentialStatus> {
    state.auth.save_credentials(credentials)
}

/// Where the "How do I get these?" links in the sign-in setup lead. The
/// guides can be moved by building with DOWNLOADERR_DOCS_URL set.
const DOCS_URL: &str = match option_env!("DOWNLOADERR_DOCS_URL") {
    Some(u) => u,
    None => "https://github.com/rachanagouthamkk-max/downloaderr/blob/main/docs",
};

/// Opens one of a fixed set of help pages in the default browser.
#[tauri::command]
pub async fn open_help(app: AppHandle, page: String) -> AppResult<()> {
    let url = match page.as_str() {
        "google-guide" => format!("{DOCS_URL}/SETUP_GOOGLE.md"),
        "microsoft-guide" => format!("{DOCS_URL}/SETUP_MICROSOFT.md"),
        "google-console" => "https://console.cloud.google.com/apis/credentials".to_string(),
        "microsoft-portal" => {
            "https://entra.microsoft.com/#view/Microsoft_AAD_RegisteredApps/ApplicationsListBlade".to_string()
        }
        _ => return Err(AppError::invalid("Unknown help page.")),
    };
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| AppError::new("open", format!("Couldn't open the browser: {e}")))
}

#[tauri::command]
pub async fn connect_account(app: AppHandle, state: State<'_, AppState>, provider: String) -> AppResult<Account> {
    let kind = provider_from(&provider)?;
    let handle = app.clone();
    let open = move |url: &str| -> Result<(), String> {
        handle
            .opener()
            .open_url(url.to_string(), None::<&str>)
            .map_err(|e| e.to_string())
    };
    let account = state.auth.connect(kind, &open).await?;
    if let Ok(list) = state.auth.accounts() {
        events::emit(&crate::TauriSink::new(app.clone()), events::ACCOUNTS, &list);
    }
    Ok(account)
}

#[tauri::command]
pub async fn disconnect_account(app: AppHandle, state: State<'_, AppState>, account_id: String) -> AppResult<()> {
    state.auth.disconnect(&account_id).await?;
    if let Ok(list) = state.auth.accounts() {
        events::emit(&crate::TauriSink::new(app.clone()), events::ACCOUNTS, &list);
    }
    Ok(())
}

#[tauri::command]
pub async fn reveal(app: AppHandle, state: State<'_, AppState>, task_id: i64, file_id: Option<i64>) -> AppResult<()> {
    let path = state.engine.reveal_path(task_id, file_id)?;
    let result = if path.is_dir() {
        app.opener()
            .open_path(path.to_string_lossy().to_string(), None::<&str>)
    } else {
        app.opener().reveal_item_in_dir(&path)
    };
    result.map_err(|e| AppError::new("open", format!("Couldn't open the folder: {e}")))
}
