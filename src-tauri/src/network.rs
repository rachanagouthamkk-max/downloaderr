//! Connectivity checks against the providers' own API hosts, so "online"
//! means "Google Drive / Microsoft Graph are reachable", not just "Wi-Fi on".

use std::collections::HashSet;
use std::time::Duration;

use async_trait::async_trait;
use reqwest::Client;
use serde::Serialize;

use crate::domain::status::ProviderKind;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkState {
    pub online: bool,
    pub google: bool,
    pub onedrive: bool,
    /// False until the first check completes.
    pub checked: bool,
}

impl Default for NetworkState {
    fn default() -> Self {
        NetworkState {
            online: true,
            google: true,
            onedrive: true,
            checked: false,
        }
    }
}

impl NetworkState {
    pub fn offline_providers(&self) -> HashSet<ProviderKind> {
        let mut s = HashSet::new();
        if !self.online {
            return s;
        }
        if !self.google {
            s.insert(ProviderKind::Google);
        }
        if !self.onedrive {
            s.insert(ProviderKind::OneDrive);
        }
        s
    }
}

#[async_trait]
pub trait NetworkProbe: Send + Sync {
    async fn check(&self) -> NetworkState;
}

pub struct HttpNetworkProbe {
    http: Client,
}

impl HttpNetworkProbe {
    pub fn new(http: Client) -> Self {
        HttpNetworkProbe { http }
    }

    async fn reachable(&self, url: &str) -> bool {
        // Any HTTP response (even 401/404) proves the host is reachable.
        self.http
            .head(url)
            .timeout(Duration::from_secs(6))
            .send()
            .await
            .is_ok()
    }
}

#[async_trait]
impl NetworkProbe for HttpNetworkProbe {
    async fn check(&self) -> NetworkState {
        let (google, onedrive) = tokio::join!(
            self.reachable("https://www.googleapis.com/drive/v3/about"),
            self.reachable("https://graph.microsoft.com/v1.0/")
        );
        NetworkState {
            online: google || onedrive,
            google,
            onedrive,
            checked: true,
        }
    }
}
