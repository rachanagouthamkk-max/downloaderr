//! Account management: OAuth sign-in, token refresh and secure storage.

pub mod oauth;
pub mod secrets;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use reqwest::Client;
use serde::{Deserialize, Serialize};

use crate::db::Database;
use crate::domain::status::ProviderKind;
use crate::error::{AppError, AppResult};
use crate::model::{now_millis, Account};
use crate::providers::ProviderError;
use oauth::{OAuthConfig, RefreshError};
use secrets::SecretStore;

/// Supplies access tokens to providers and the download engine.
#[async_trait]
pub trait TokenSource: Send + Sync {
    /// Account ids connected for a provider, in the order to try them.
    fn account_ids(&self, provider: ProviderKind) -> Vec<String>;
    async fn access_token(&self, account_id: &str, force_refresh: bool) -> Result<String, ProviderError>;
}

/// Developer credentials registered with Google and Microsoft.
///
/// Resolution order (first non-empty wins):
/// 1. `credentials.json` in the app data folder,
/// 2. environment variables at runtime,
/// 3. environment variables at build time (`option_env!`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OAuthCredentials {
    pub google_client_id: Option<String>,
    pub google_client_secret: Option<String>,
    pub google_api_key: Option<String>,
    pub microsoft_client_id: Option<String>,
    pub microsoft_tenant: Option<String>,
}

fn pick(file: Option<String>, runtime: &str, build: Option<&'static str>) -> Option<String> {
    file.filter(|s| !s.trim().is_empty())
        .or_else(|| std::env::var(runtime).ok().filter(|s| !s.trim().is_empty()))
        .or_else(|| build.map(|s| s.to_string()).filter(|s| !s.trim().is_empty()))
        .map(|s| s.trim().to_string())
}

pub const CREDENTIALS_FILE: &str = "credentials.json";

impl OAuthCredentials {
    /// The values saved in `credentials.json` only (no environment fallback).
    pub fn read_file(data_dir: &Path) -> Self {
        std::fs::read_to_string(data_dir.join(CREDENTIALS_FILE))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn load(data_dir: &Path) -> Self {
        let file = Self::read_file(data_dir);
        OAuthCredentials {
            google_client_id: pick(
                file.google_client_id,
                "DOWNLOADERR_GOOGLE_CLIENT_ID",
                option_env!("DOWNLOADERR_GOOGLE_CLIENT_ID"),
            ),
            google_client_secret: pick(
                file.google_client_secret,
                "DOWNLOADERR_GOOGLE_CLIENT_SECRET",
                option_env!("DOWNLOADERR_GOOGLE_CLIENT_SECRET"),
            ),
            google_api_key: pick(
                file.google_api_key,
                "DOWNLOADERR_GOOGLE_API_KEY",
                option_env!("DOWNLOADERR_GOOGLE_API_KEY"),
            ),
            microsoft_client_id: pick(
                file.microsoft_client_id,
                "DOWNLOADERR_MICROSOFT_CLIENT_ID",
                option_env!("DOWNLOADERR_MICROSOFT_CLIENT_ID"),
            ),
            microsoft_tenant: pick(
                file.microsoft_tenant,
                "DOWNLOADERR_MICROSOFT_TENANT",
                option_env!("DOWNLOADERR_MICROSOFT_TENANT"),
            ),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialStatus {
    pub google: bool,
    pub google_public_links: bool,
    pub microsoft: bool,
}

/// What the in-app sign-in setup form shows. Client IDs are not secret and are
/// shown so they can be checked; the client secret and API key are only
/// reported as saved or not.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialSetup {
    pub google_client_id: Option<String>,
    pub google_client_secret_saved: bool,
    pub google_api_key_saved: bool,
    pub microsoft_client_id: Option<String>,
    pub microsoft_tenant: Option<String>,
}

/// Values typed into the setup form. `None` keeps what is saved, an empty
/// string removes it, anything else replaces it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CredentialsInput {
    pub google_client_id: Option<String>,
    pub google_client_secret: Option<String>,
    pub google_api_key: Option<String>,
    pub microsoft_client_id: Option<String>,
    pub microsoft_tenant: Option<String>,
}

pub fn merge_field(saved: &mut Option<String>, typed: Option<String>) {
    if let Some(v) = typed {
        let v = v.trim().to_string();
        *saved = if v.is_empty() { None } else { Some(v) };
    }
}

fn is_guid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 5
        && parts
            .iter()
            .zip([8usize, 4, 4, 4, 12])
            .all(|(p, n)| p.len() == n && p.chars().all(|c| c.is_ascii_hexdigit()))
}

/// Checks pasted values for the usual mix-ups before they are saved.
pub fn validate_credentials(c: &OAuthCredentials) -> Result<(), String> {
    if let Some(id) = &c.google_client_id {
        if !id.ends_with(".apps.googleusercontent.com") {
            return Err("The Google client ID should end with \".apps.googleusercontent.com\". \
Copy the Client ID of the Desktop app credential, not the project ID or the API key."
                .into());
        }
        if c.google_client_secret.is_none() {
            return Err("Also paste the Google client secret shown next to the client ID.".into());
        }
    } else if c.google_client_secret.is_some() {
        return Err("Paste the Google client ID as well as the client secret.".into());
    }
    if let Some(key) = &c.google_api_key {
        if key.contains(char::is_whitespace) || key.len() < 20 {
            return Err("That Google API key doesn't look complete.".into());
        }
    }
    if let Some(id) = &c.microsoft_client_id {
        if !is_guid(id) {
            return Err("The Microsoft client ID is the \"Application (client) ID\" on the app's Overview page, \
for example 1a2b3c4d-1234-5678-9abc-1234567890ab."
                .into());
        }
    }
    if let Some(t) = &c.microsoft_tenant {
        if t.contains('/') || t.contains(char::is_whitespace) {
            return Err("The Microsoft tenant should be \"common\", a tenant ID or a domain.".into());
        }
    }
    Ok(())
}

struct CachedToken {
    token: String,
    expires_at: Instant,
}

pub struct AuthManager {
    http: Client,
    db: Arc<Database>,
    secrets: Arc<dyn SecretStore>,
    creds: RwLock<OAuthCredentials>,
    /// Shared with the Google Drive provider so a key saved in Settings is
    /// used for public links straight away.
    google_api_key: Arc<RwLock<Option<String>>>,
    data_dir: Option<PathBuf>,
    cache: tokio::sync::Mutex<HashMap<String, CachedToken>>,
}

fn secret_key(account_id: &str) -> String {
    format!("refresh:{account_id}")
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoogleAbout {
    user: Option<GoogleUser>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoogleUser {
    display_name: Option<String>,
    email_address: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphMe {
    display_name: Option<String>,
    mail: Option<String>,
    user_principal_name: Option<String>,
}

impl AuthManager {
    pub fn new(http: Client, db: Arc<Database>, secrets: Arc<dyn SecretStore>, creds: OAuthCredentials) -> Self {
        let google_api_key = Arc::new(RwLock::new(creds.google_api_key.clone()));
        AuthManager {
            http,
            db,
            secrets,
            creds: RwLock::new(creds),
            google_api_key,
            data_dir: None,
            cache: tokio::sync::Mutex::new(HashMap::new()),
        }
    }

    /// Lets credentials typed into Settings be saved to `credentials.json`
    /// in this folder.
    pub fn with_data_dir(mut self, data_dir: PathBuf) -> Self {
        self.data_dir = Some(data_dir);
        self
    }

    fn creds(&self) -> OAuthCredentials {
        self.creds.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn credential_status(&self) -> CredentialStatus {
        let c = self.creds();
        CredentialStatus {
            google: c.google_client_id.is_some() && c.google_client_secret.is_some(),
            google_public_links: c.google_api_key.is_some(),
            microsoft: c.microsoft_client_id.is_some(),
        }
    }

    pub fn credential_setup(&self) -> CredentialSetup {
        let c = self.creds();
        CredentialSetup {
            google_client_id: c.google_client_id,
            google_client_secret_saved: c.google_client_secret.is_some(),
            google_api_key_saved: c.google_api_key.is_some(),
            microsoft_client_id: c.microsoft_client_id,
            microsoft_tenant: c.microsoft_tenant,
        }
    }

    /// The Google API key slot shared with the Google Drive provider.
    pub fn google_api_key_slot(&self) -> Arc<RwLock<Option<String>>> {
        self.google_api_key.clone()
    }

    pub fn google_api_key(&self) -> Option<String> {
        self.google_api_key.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Saves credentials typed into Settings and starts using them at once.
    pub fn save_credentials(&self, input: CredentialsInput) -> AppResult<CredentialStatus> {
        let dir = self
            .data_dir
            .clone()
            .ok_or_else(|| AppError::new("not_configured", "Saving sign-in details isn't available here."))?;
        // Merge into the values in use, so keys that came with the build are
        // kept while others are added.
        let mut next = self.creds();
        merge_field(&mut next.google_client_id, input.google_client_id);
        merge_field(&mut next.google_client_secret, input.google_client_secret);
        merge_field(&mut next.google_api_key, input.google_api_key);
        merge_field(&mut next.microsoft_client_id, input.microsoft_client_id);
        merge_field(&mut next.microsoft_tenant, input.microsoft_tenant);
        validate_credentials(&next).map_err(|m| AppError::new("invalid_credentials", m))?;

        let json = serde_json::to_string_pretty(&next).map_err(AppError::from)?;
        std::fs::create_dir_all(&dir)?;
        let tmp = dir.join(format!("{CREDENTIALS_FILE}.tmp"));
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, dir.join(CREDENTIALS_FILE))?;

        *self.google_api_key.write().unwrap_or_else(|e| e.into_inner()) = next.google_api_key.clone();
        *self.creds.write().unwrap_or_else(|e| e.into_inner()) = next;
        Ok(self.credential_status())
    }

    fn config(&self, provider: ProviderKind) -> AppResult<OAuthConfig> {
        let creds = self.creds();
        match provider {
            ProviderKind::Google => {
                let client_id = creds.google_client_id.clone().ok_or_else(|| {
                    AppError::new(
                        "not_configured",
                        "Google sign-in isn't set up yet. Click Sign in and add your Google keys.",
                    )
                    .with_provider(provider)
                })?;
                Ok(OAuthConfig {
                    auth_url: "https://accounts.google.com/o/oauth2/v2/auth".into(),
                    token_url: "https://oauth2.googleapis.com/token".into(),
                    client_id,
                    client_secret: creds.google_client_secret.clone(),
                    scopes: "https://www.googleapis.com/auth/drive.readonly".into(),
                    loopback_host: "127.0.0.1",
                    extra_auth_params: vec![
                        ("access_type".into(), "offline".into()),
                        ("prompt".into(), "consent select_account".into()),
                        ("include_granted_scopes".into(), "true".into()),
                    ],
                    scope_on_token_requests: false,
                })
            }
            ProviderKind::OneDrive => {
                let client_id = creds.microsoft_client_id.clone().ok_or_else(|| {
                    AppError::new(
                        "not_configured",
                        "Microsoft sign-in isn't set up yet. Click Sign in and add your Microsoft key.",
                    )
                    .with_provider(provider)
                })?;
                let tenant = creds
                    .microsoft_tenant
                    .clone()
                    .unwrap_or_else(|| "common".to_string());
                Ok(OAuthConfig {
                    auth_url: format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/authorize"),
                    token_url: format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/token"),
                    client_id,
                    client_secret: None,
                    scopes: "offline_access User.Read Files.Read.All".into(),
                    loopback_host: "localhost",
                    extra_auth_params: vec![("prompt".into(), "select_account".into())],
                    scope_on_token_requests: true,
                })
            }
        }
    }

    pub fn accounts(&self) -> AppResult<Vec<Account>> {
        self.db.list_accounts()
    }

    async fn store_secret(&self, key: String, value: String) -> AppResult<()> {
        let store = self.secrets.clone();
        tokio::task::spawn_blocking(move || store.set(&key, &value))
            .await
            .map_err(|e| AppError::internal(e))?
            .map_err(|e| AppError::new("keychain", format!("Couldn't save the sign-in securely: {e}")))
    }

    async fn load_secret(&self, key: String) -> Result<Option<String>, String> {
        let store = self.secrets.clone();
        tokio::task::spawn_blocking(move || store.get(&key))
            .await
            .map_err(|e| e.to_string())?
    }

    async fn fetch_identity(&self, provider: ProviderKind, token: &str) -> AppResult<(String, Option<String>)> {
        let fail = || AppError::new("auth", "Signed in, but couldn't read the account's email address.");
        match provider {
            ProviderKind::Google => {
                let about: GoogleAbout = self
                    .http
                    .get("https://www.googleapis.com/drive/v3/about")
                    .query(&[("fields", "user(displayName,emailAddress)")])
                    .bearer_auth(token)
                    .send()
                    .await
                    .map_err(|_| fail())?
                    .error_for_status()
                    .map_err(|_| fail())?
                    .json()
                    .await
                    .map_err(|_| fail())?;
                let user = about.user.ok_or_else(fail)?;
                Ok((user.email_address.ok_or_else(fail)?, user.display_name))
            }
            ProviderKind::OneDrive => {
                let me: GraphMe = self
                    .http
                    .get("https://graph.microsoft.com/v1.0/me")
                    .query(&[("$select", "displayName,mail,userPrincipalName")])
                    .bearer_auth(token)
                    .send()
                    .await
                    .map_err(|_| fail())?
                    .error_for_status()
                    .map_err(|_| fail())?
                    .json()
                    .await
                    .map_err(|_| fail())?;
                let email = me.mail.or(me.user_principal_name).ok_or_else(fail)?;
                Ok((email, me.display_name))
            }
        }
    }

    /// Runs the browser sign-in flow and stores the refresh token in the OS
    /// credential store.
    pub async fn connect(
        &self,
        provider: ProviderKind,
        open_url: &(dyn Fn(&str) -> Result<(), String> + Send + Sync),
    ) -> AppResult<Account> {
        let cfg = self.config(provider)?;
        let tokens = oauth::authorize(&self.http, &cfg, open_url).await?;
        let refresh = tokens.refresh_token.clone().ok_or_else(|| {
            AppError::new(
                "auth",
                "The provider didn't grant offline access. Remove Downloaderr from your account's connected apps and sign in again.",
            )
        })?;
        let (email, display_name) = self.fetch_identity(provider, &tokens.access_token).await?;
        let id = format!("{}:{}", provider.as_str(), email.to_lowercase());
        self.store_secret(secret_key(&id), refresh).await?;
        let account = Account {
            id: id.clone(),
            provider,
            email,
            display_name,
            added_at: now_millis(),
        };
        self.db.upsert_account(&account)?;
        let expires = Instant::now() + Duration::from_secs(tokens.expires_in.unwrap_or(3600));
        self.cache.lock().await.insert(
            id,
            CachedToken {
                token: tokens.access_token,
                expires_at: expires,
            },
        );
        Ok(account)
    }

    pub async fn disconnect(&self, account_id: &str) -> AppResult<()> {
        self.cache.lock().await.remove(account_id);
        let store = self.secrets.clone();
        let key = secret_key(account_id);
        tokio::task::spawn_blocking(move || store.delete(&key))
            .await
            .map_err(|e| AppError::internal(e))?
            .map_err(|e| AppError::new("keychain", format!("Couldn't remove the saved sign-in: {e}")))?;
        self.db.delete_account(account_id)
    }
}

#[async_trait]
impl TokenSource for AuthManager {
    fn account_ids(&self, provider: ProviderKind) -> Vec<String> {
        self.db
            .list_accounts()
            .unwrap_or_default()
            .into_iter()
            .filter(|a| a.provider == provider)
            .map(|a| a.id)
            .collect()
    }

    async fn access_token(&self, account_id: &str, force_refresh: bool) -> Result<String, ProviderError> {
        let mut cache = self.cache.lock().await;
        if !force_refresh {
            if let Some(c) = cache.get(account_id) {
                if c.expires_at > Instant::now() + Duration::from_secs(60) {
                    return Ok(c.token.clone());
                }
            }
        }
        let provider = account_id
            .split(':')
            .next()
            .and_then(ProviderKind::parse)
            .ok_or(ProviderError::AuthRequired)?;
        let cfg = self
            .config(provider)
            .map_err(|e| ProviderError::NotConfigured(e.message))?;
        let refresh_token = self
            .load_secret(secret_key(account_id))
            .await
            .map_err(|_| ProviderError::AuthRequired)?
            .ok_or(ProviderError::AuthRequired)?;
        match oauth::refresh(&self.http, &cfg, &refresh_token).await {
            Ok(t) => {
                if let Some(new_refresh) = t.refresh_token.clone() {
                    if new_refresh != refresh_token {
                        let _ = self.store_secret(secret_key(account_id), new_refresh).await;
                    }
                }
                let expires = Instant::now() + Duration::from_secs(t.expires_in.unwrap_or(3600));
                cache.insert(
                    account_id.to_string(),
                    CachedToken {
                        token: t.access_token.clone(),
                        expires_at: expires,
                    },
                );
                Ok(t.access_token)
            }
            Err(RefreshError::Invalid) => {
                cache.remove(account_id);
                Err(ProviderError::AuthRequired)
            }
            Err(RefreshError::Network(m)) => Err(ProviderError::Network(m)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use secrets::MemoryStore;

    const GOOGLE_ID: &str = "1234567890-abc.apps.googleusercontent.com";
    const MS_ID: &str = "1a2b3c4d-1234-5678-9abc-1234567890ab";

    fn manager(dir: &Path) -> AuthManager {
        let db = Arc::new(Database::open_in_memory().unwrap());
        AuthManager::new(Client::new(), db, Arc::new(MemoryStore::default()), OAuthCredentials::default())
            .with_data_dir(dir.to_path_buf())
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dl-creds-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn saved_keys_turn_sign_in_on_without_restarting() {
        let dir = temp_dir("save");
        let auth = manager(&dir);
        assert!(!auth.credential_status().google);
        let status = auth
            .save_credentials(CredentialsInput {
                google_client_id: Some(format!("  {GOOGLE_ID} ")),
                google_client_secret: Some("GOCSPX-secret".into()),
                google_api_key: Some("AIzaSyA-0123456789abcdefghij".into()),
                microsoft_client_id: Some(MS_ID.into()),
                ..Default::default()
            })
            .unwrap();
        assert!(status.google && status.microsoft && status.google_public_links);
        assert_eq!(auth.google_api_key().as_deref(), Some("AIzaSyA-0123456789abcdefghij"));
        let setup = auth.credential_setup();
        assert_eq!(setup.google_client_id.as_deref(), Some(GOOGLE_ID), "values are trimmed");
        assert!(setup.google_client_secret_saved);
        // Written to disk and read back on the next start.
        let reloaded = OAuthCredentials::read_file(&dir);
        assert_eq!(reloaded.microsoft_client_id.as_deref(), Some(MS_ID));
        assert!(auth.config(ProviderKind::Google).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn untouched_fields_are_kept_and_empty_fields_are_removed() {
        let dir = temp_dir("merge");
        let auth = manager(&dir);
        auth.save_credentials(CredentialsInput {
            google_client_id: Some(GOOGLE_ID.into()),
            google_client_secret: Some("GOCSPX-secret".into()),
            google_api_key: Some("AIzaSyA-0123456789abcdefghij".into()),
            ..Default::default()
        })
        .unwrap();
        let status = auth
            .save_credentials(CredentialsInput {
                microsoft_client_id: Some(MS_ID.into()),
                google_api_key: Some(String::new()),
                ..Default::default()
            })
            .unwrap();
        assert!(status.google, "Google keys kept");
        assert!(status.microsoft);
        assert!(!status.google_public_links, "API key removed");
        assert_eq!(auth.google_api_key(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn common_paste_mistakes_are_rejected_and_nothing_is_saved() {
        let dir = temp_dir("bad");
        let auth = manager(&dir);
        let err = auth
            .save_credentials(CredentialsInput {
                google_client_id: Some("my-project-123".into()),
                google_client_secret: Some("GOCSPX-secret".into()),
                ..Default::default()
            })
            .unwrap_err();
        assert_eq!(err.code, "invalid_credentials");
        assert!(!dir.join(CREDENTIALS_FILE).exists());
        assert!(auth
            .save_credentials(CredentialsInput {
                google_client_id: Some(GOOGLE_ID.into()),
                ..Default::default()
            })
            .is_err(), "a Google client ID needs its secret");
        assert!(auth
            .save_credentials(CredentialsInput {
                microsoft_client_id: Some("not-a-guid".into()),
                ..Default::default()
            })
            .is_err());
        assert!(!auth.credential_status().google);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn guid_check() {
        assert!(is_guid(MS_ID));
        assert!(!is_guid("1a2b3c4d-1234-5678-9abc-1234567890a"));
        assert!(!is_guid("zzzzzzzz-1234-5678-9abc-1234567890ab"));
    }
}
