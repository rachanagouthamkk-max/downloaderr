//! Account management: OAuth sign-in, token refresh and secure storage.

pub mod oauth;
pub mod secrets;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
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

impl OAuthCredentials {
    pub fn load(data_dir: &Path) -> Self {
        let file: OAuthCredentials = std::fs::read_to_string(data_dir.join("credentials.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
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

struct CachedToken {
    token: String,
    expires_at: Instant,
}

pub struct AuthManager {
    http: Client,
    db: Arc<Database>,
    secrets: Arc<dyn SecretStore>,
    creds: OAuthCredentials,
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
        AuthManager {
            http,
            db,
            secrets,
            creds,
            cache: tokio::sync::Mutex::new(HashMap::new()),
        }
    }

    pub fn credential_status(&self) -> CredentialStatus {
        CredentialStatus {
            google: self.creds.google_client_id.is_some(),
            google_public_links: self.creds.google_api_key.is_some(),
            microsoft: self.creds.microsoft_client_id.is_some(),
        }
    }

    pub fn google_api_key(&self) -> Option<String> {
        self.creds.google_api_key.clone()
    }

    fn config(&self, provider: ProviderKind) -> AppResult<OAuthConfig> {
        match provider {
            ProviderKind::Google => {
                let client_id = self.creds.google_client_id.clone().ok_or_else(|| {
                    AppError::new(
                        "not_configured",
                        "Google sign-in isn't set up in this build. See docs/SETUP_GOOGLE.md.",
                    )
                    .with_provider(provider)
                })?;
                Ok(OAuthConfig {
                    auth_url: "https://accounts.google.com/o/oauth2/v2/auth".into(),
                    token_url: "https://oauth2.googleapis.com/token".into(),
                    client_id,
                    client_secret: self.creds.google_client_secret.clone(),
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
                let client_id = self.creds.microsoft_client_id.clone().ok_or_else(|| {
                    AppError::new(
                        "not_configured",
                        "Microsoft sign-in isn't set up in this build. See docs/SETUP_MICROSOFT.md.",
                    )
                    .with_provider(provider)
                })?;
                let tenant = self
                    .creds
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
