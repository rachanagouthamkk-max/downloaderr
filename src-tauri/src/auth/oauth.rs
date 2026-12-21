//! OAuth 2.0 authorization-code flow with PKCE and a loopback redirect, as
//! recommended for desktop apps by both Google and Microsoft. The browser
//! opens the provider's own sign-in page; Downloaderr never sees passwords.

use std::time::Duration;

use rand::{distributions::Alphanumeric, Rng};
use reqwest::{Client, Url};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::domain::links::{base64url_nopad, parse_url};
use crate::error::AppError;

#[derive(Debug, Clone)]
pub struct OAuthConfig {
    pub auth_url: String,
    pub token_url: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub scopes: String,
    /// "127.0.0.1" (Google) or "localhost" (Microsoft).
    pub loopback_host: &'static str,
    pub extra_auth_params: Vec<(String, String)>,
    /// Microsoft expects `scope` on token requests too.
    pub scope_on_token_requests: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_in: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct TokenError {
    error: Option<String>,
    error_description: Option<String>,
}

#[derive(Debug)]
pub enum RefreshError {
    /// The refresh token was revoked or expired: sign in again.
    Invalid,
    Network(String),
}

pub fn random_string(len: usize) -> String {
    rand::thread_rng()
        .sample_iter(&Alphanumeric)
        .take(len)
        .map(char::from)
        .collect()
}

/// RFC 7636 verifier and S256 challenge.
pub fn pkce_pair() -> (String, String) {
    let verifier = random_string(64);
    let digest = Sha256::digest(verifier.as_bytes());
    (verifier.clone(), base64url_nopad(&digest))
}

const SUCCESS_PAGE: &str = "<!doctype html><html><head><meta charset=\"utf-8\"><title>Downloaderr</title>\
<style>body{font-family:system-ui,sans-serif;background:#0b0b0b;color:#fff;display:grid;place-items:center;height:100vh;margin:0}\
div{text-align:center}h1{font-weight:600;font-size:22px}p{color:#a6a6a6}</style></head>\
<body><div><h1>You're signed in</h1><p>You can close this tab and return to Downloaderr.</p></div></body></html>";

const FAILURE_PAGE: &str = "<!doctype html><html><head><meta charset=\"utf-8\"><title>Downloaderr</title>\
<style>body{font-family:system-ui,sans-serif;background:#0b0b0b;color:#fff;display:grid;place-items:center;height:100vh;margin:0}\
div{text-align:center}h1{font-weight:600;font-size:22px}p{color:#a6a6a6}</style></head>\
<body><div><h1>Sign-in didn't finish</h1><p>Return to Downloaderr and try again.</p></div></body></html>";

async fn accept_optional(l: &Option<TcpListener>) -> std::io::Result<(TcpStream, std::net::SocketAddr)> {
    match l {
        Some(l) => l.accept().await,
        None => std::future::pending().await,
    }
}

async fn read_request_target(stream: &mut TcpStream) -> Option<String> {
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 1024];
    let read = async {
        loop {
            let n = stream.read(&mut chunk).await.ok()?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() > 16 * 1024 {
                break;
            }
        }
        Some(())
    };
    tokio::time::timeout(Duration::from_secs(10), read).await.ok()??;
    let text = String::from_utf8_lossy(&buf);
    let line = text.lines().next()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?;
    let target = parts.next()?;
    if method != "GET" {
        return None;
    }
    Some(target.to_string())
}

async fn respond(stream: &mut TcpStream, status: &str, body: &str) {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// Opens the provider sign-in page and waits (up to 5 minutes) for the
/// redirect back to a one-time local listener.
pub async fn authorize(
    http: &Client,
    cfg: &OAuthConfig,
    open_url: &(dyn Fn(&str) -> Result<(), String> + Send + Sync),
) -> Result<TokenResponse, AppError> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| AppError::new("auth", format!("Couldn't start the sign-in listener: {e}")))?;
    let port = listener
        .local_addr()
        .map_err(|e| AppError::new("auth", e.to_string()))?
        .port();
    // Browsers may resolve "localhost" to ::1 first.
    let listener6 = if cfg.loopback_host == "localhost" {
        TcpListener::bind(("::1", port)).await.ok()
    } else {
        None
    };
    let redirect_uri = format!("http://{}:{port}", cfg.loopback_host);
    let (verifier, challenge) = pkce_pair();
    let state = random_string(32);

    let mut params: Vec<(String, String)> = vec![
        ("client_id".into(), cfg.client_id.clone()),
        ("redirect_uri".into(), redirect_uri.clone()),
        ("response_type".into(), "code".into()),
        ("scope".into(), cfg.scopes.clone()),
        ("code_challenge".into(), challenge),
        ("code_challenge_method".into(), "S256".into()),
        ("state".into(), state.clone()),
    ];
    params.extend(cfg.extra_auth_params.iter().cloned());
    let url = Url::parse_with_params(&cfg.auth_url, &params)
        .map_err(|e| AppError::new("auth", format!("Invalid sign-in URL: {e}")))?;
    open_url(url.as_str()).map_err(|e| AppError::new("auth", format!("Couldn't open the browser: {e}")))?;

    let deadline = tokio::time::sleep(Duration::from_secs(300));
    tokio::pin!(deadline);
    let code = loop {
        let accepted = tokio::select! {
            r = listener.accept() => r,
            r = accept_optional(&listener6) => r,
            _ = &mut deadline => {
                return Err(AppError::new("auth_timeout", "Sign-in timed out. Please try again."));
            }
        };
        let Ok((mut stream, _)) = accepted else { continue };
        let Some(target) = read_request_target(&mut stream).await else {
            respond(&mut stream, "400 Bad Request", FAILURE_PAGE).await;
            continue;
        };
        let Some(parsed) = parse_url(&format!("http://127.0.0.1{target}")) else {
            respond(&mut stream, "400 Bad Request", FAILURE_PAGE).await;
            continue;
        };
        let got_state = parsed.query_value("state").map(|s| s.to_string());
        if let Some(err) = parsed.query_value("error") {
            respond(&mut stream, "200 OK", FAILURE_PAGE).await;
            let msg = if err == "access_denied" {
                "Sign-in was cancelled.".to_string()
            } else {
                let detail = parsed.query_value("error_description").unwrap_or(err);
                format!("Sign-in failed: {detail}")
            };
            return Err(AppError::new("auth", msg));
        }
        match (parsed.query_value("code"), got_state) {
            (Some(code), Some(s)) if s == state => {
                respond(&mut stream, "200 OK", SUCCESS_PAGE).await;
                break code.to_string();
            }
            (Some(_), _) => {
                respond(&mut stream, "400 Bad Request", FAILURE_PAGE).await;
                return Err(AppError::new("auth", "Sign-in response didn't match. Please try again."));
            }
            // favicon.ico and other stray requests
            _ => respond(&mut stream, "404 Not Found", FAILURE_PAGE).await,
        }
    };

    let mut form: Vec<(&str, String)> = vec![
        ("client_id", cfg.client_id.clone()),
        ("code", code),
        ("redirect_uri", redirect_uri),
        ("grant_type", "authorization_code".into()),
        ("code_verifier", verifier),
    ];
    if let Some(secret) = &cfg.client_secret {
        form.push(("client_secret", secret.clone()));
    }
    if cfg.scope_on_token_requests {
        form.push(("scope", cfg.scopes.clone()));
    }
    let resp = http
        .post(&cfg.token_url)
        .form(&form)
        .send()
        .await
        .map_err(|_| AppError::new("network", "Couldn't reach the sign-in server. Check your connection."))?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let detail = serde_json::from_str::<TokenError>(&body)
            .ok()
            .and_then(|e| e.error_description.or(e.error))
            .unwrap_or_else(|| format!("HTTP {status}"));
        return Err(AppError::new("auth", format!("Sign-in failed: {detail}")));
    }
    serde_json::from_str::<TokenResponse>(&body)
        .map_err(|_| AppError::new("auth", "The sign-in server returned an unexpected response."))
}

pub async fn refresh(http: &Client, cfg: &OAuthConfig, refresh_token: &str) -> Result<TokenResponse, RefreshError> {
    let mut form: Vec<(&str, String)> = vec![
        ("client_id", cfg.client_id.clone()),
        ("grant_type", "refresh_token".into()),
        ("refresh_token", refresh_token.to_string()),
    ];
    if let Some(secret) = &cfg.client_secret {
        form.push(("client_secret", secret.clone()));
    }
    if cfg.scope_on_token_requests {
        form.push(("scope", cfg.scopes.clone()));
    }
    let resp = http
        .post(&cfg.token_url)
        .form(&form)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| RefreshError::Network(if e.is_timeout() { "timed out".into() } else { "connection failed".into() }))?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if status.is_success() {
        return serde_json::from_str::<TokenResponse>(&body).map_err(|_| RefreshError::Network("bad response".into()));
    }
    if status.as_u16() == 400 || status.as_u16() == 401 {
        return Err(RefreshError::Invalid);
    }
    Err(RefreshError::Network(format!("HTTP {status}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_challenge_is_s256_of_verifier() {
        let (v, c) = pkce_pair();
        assert_eq!(v.len(), 64);
        assert_eq!(c, base64url_nopad(&Sha256::digest(v.as_bytes())));
        assert!(!c.contains('=') && !c.contains('+') && !c.contains('/'));
    }

    #[test]
    fn rfc7636_example() {
        // Appendix B of RFC 7636.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = base64url_nopad(&Sha256::digest(verifier.as_bytes()));
        assert_eq!(challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }
}
