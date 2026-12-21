//! Microsoft OneDrive (Personal and for Business) and SharePoint through
//! Microsoft Graph.
//!
//! Sharing links are opened with `GET /shares/{shareId}/driveItem`, which
//! works for OneDrive Personal, OneDrive for Business and SharePoint document
//! libraries. Microsoft Graph requires a signed-in account even for links
//! shared with "Anyone", so this provider has no anonymous mode.
//!
//! Downloads use the short-lived pre-authenticated
//! `@microsoft.graph.downloadUrl`, which supports HTTP range requests and is
//! refreshed automatically when it expires.

use std::time::Duration;

use async_trait::async_trait;
use reqwest::{Client, RequestBuilder, Response};
use serde::Deserialize;

use super::{network_error, retry_after, CloudProvider, Creds, DownloadSource, Page, ProviderError, RemoteItem, RemoteRef};
use crate::domain::http::{classify_forbidden, Forbidden};
use crate::domain::links::{onedrive_share_id, LinkTarget};
use crate::domain::status::ProviderKind;
use crate::model::{Checksum, ChecksumKind};

const GRAPH: &str = "https://graph.microsoft.com/v1.0";

pub struct OneDrive {
    http: Client,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DItem {
    id: String,
    #[serde(default)]
    name: String,
    size: Option<u64>,
    e_tag: Option<String>,
    c_tag: Option<String>,
    file: Option<DFile>,
    folder: Option<DFolder>,
    package: Option<serde_json::Value>,
    parent_reference: Option<DParent>,
    last_modified_date_time: Option<String>,
    remote_item: Option<DRemote>,
    #[serde(rename = "@microsoft.graph.downloadUrl")]
    download_url: Option<String>,
    #[serde(default)]
    thumbnails: Vec<DThumbSet>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DRemote {
    id: String,
    size: Option<u64>,
    file: Option<DFile>,
    folder: Option<DFolder>,
    parent_reference: Option<DParent>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DFile {
    mime_type: Option<String>,
    hashes: Option<DHashes>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DHashes {
    quick_xor_hash: Option<String>,
    sha1_hash: Option<String>,
    sha256_hash: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DFolder {
    child_count: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DParent {
    drive_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DThumbSet {
    medium: Option<DThumb>,
    small: Option<DThumb>,
}

#[derive(Debug, Deserialize)]
struct DThumb {
    url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DList {
    #[serde(default)]
    value: Vec<DItem>,
    #[serde(rename = "@odata.nextLink")]
    next_link: Option<String>,
}

fn checksum_of(file: Option<&DFile>) -> Option<Checksum> {
    let h = file?.hashes.as_ref()?;
    if let Some(v) = &h.sha256_hash {
        return Some(Checksum { kind: ChecksumKind::Sha256, value: v.to_ascii_lowercase() });
    }
    if let Some(v) = &h.sha1_hash {
        return Some(Checksum { kind: ChecksumKind::Sha1, value: v.to_ascii_lowercase() });
    }
    h.quick_xor_hash.as_ref().map(|v| Checksum {
        kind: ChecksumKind::QuickXor,
        value: v.clone(),
    })
}

fn to_item(d: DItem, path: Vec<String>, parent_id: Option<String>) -> RemoteItem {
    // Items shared from another drive carry their real identity in remoteItem.
    let (id, drive_id, size, file, folder) = match d.remote_item {
        Some(r) => (
            r.id,
            r.parent_reference.and_then(|p| p.drive_id),
            r.size.or(d.size),
            r.file.or(d.file),
            r.folder.or(d.folder),
        ),
        None => (
            d.id,
            d.parent_reference.and_then(|p| p.drive_id),
            d.size,
            d.file,
            d.folder,
        ),
    };
    let is_folder = folder.is_some();
    let downloadable = file.is_some();
    let note = if !is_folder && !downloadable {
        Some(if d.package.is_some() {
            "OneNote notebooks can't be downloaded as files".to_string()
        } else {
            "This item can't be downloaded".to_string()
        })
    } else {
        None
    };
    let thumbnail = d
        .thumbnails
        .first()
        .and_then(|t| t.medium.as_ref().or(t.small.as_ref()))
        .and_then(|t| t.url.clone());
    RemoteItem {
        id,
        drive_id,
        resource_key: None,
        name: d.name,
        is_folder,
        mime_type: file.as_ref().and_then(|f| f.mime_type.clone()),
        size: if is_folder { None } else { size },
        path,
        parent_id,
        thumbnail,
        checksum: checksum_of(file.as_ref()),
        version: d.c_tag.or(d.e_tag),
        export_mime: None,
        downloadable,
        note,
        modified: d.last_modified_date_time,
        child_count: folder.and_then(|f| f.child_count),
    }
}

fn map_status(status: u16, body: &str, ra: Option<Duration>) -> ProviderError {
    match status {
        401 => ProviderError::AuthRequired,
        403 => match classify_forbidden(body) {
            Forbidden::RateLimited => ProviderError::RateLimited { retry_after: ra },
            Forbidden::QuotaExceeded => ProviderError::QuotaExceeded(
                "Microsoft is limiting downloads for this account right now. Try again later.".into(),
            ),
            _ => ProviderError::AccessDenied(
                "Your Microsoft account doesn't have access to this item. Ask the owner to share it with you, \
                 or connect the account it was shared with."
                    .into(),
            ),
        },
        404 => ProviderError::NotFound,
        429 => ProviderError::RateLimited { retry_after: ra },
        503 | 509 => ProviderError::RateLimited { retry_after: ra },
        500..=599 => ProviderError::Unavailable(format!("HTTP {status}")),
        _ => ProviderError::Invalid(format!("HTTP {status}")),
    }
}

impl OneDrive {
    pub fn new(http: Client) -> Self {
        OneDrive { http }
    }

    fn authed(&self, rb: RequestBuilder, creds: &Creds) -> Result<RequestBuilder, ProviderError> {
        match &creds.token {
            Some(t) => Ok(rb.bearer_auth(t)),
            None => Err(ProviderError::AuthRequired),
        }
    }

    async fn send(&self, rb: RequestBuilder) -> Result<Response, ProviderError> {
        let resp = rb.send().await.map_err(|e| network_error(&e))?;
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        let ra = retry_after(resp.headers());
        let body = resp.text().await.unwrap_or_default();
        Err(map_status(status.as_u16(), &body, ra))
    }

    async fn get_item(&self, drive_id: Option<&str>, item_id: &str, creds: &Creds) -> Result<DItem, ProviderError> {
        let url = match drive_id {
            Some(d) => format!("{GRAPH}/drives/{d}/items/{item_id}"),
            None => format!("{GRAPH}/me/drive/items/{item_id}"),
        };
        let rb = self.authed(self.http.get(url), creds)?;
        let resp = self.send(rb).await?;
        resp.json::<DItem>().await.map_err(|e| network_error(&e))
    }

    async fn list_page(&self, url: &str, creds: &Creds) -> Result<DList, ProviderError> {
        let rb = self.authed(self.http.get(url), creds)?;
        let resp = self.send(rb).await?;
        resp.json::<DList>().await.map_err(|e| network_error(&e))
    }
}

#[async_trait]
impl CloudProvider for OneDrive {
    fn kind(&self) -> ProviderKind {
        ProviderKind::OneDrive
    }

    fn supports_anonymous(&self) -> bool {
        false
    }

    async fn resolve(&self, target: &LinkTarget, creds: &Creds) -> Result<RemoteItem, ProviderError> {
        let LinkTarget::OneDrive { share_url } = target else {
            return Err(ProviderError::Invalid("not a OneDrive link".into()));
        };
        let share_id = onedrive_share_id(share_url);
        let rb = self
            .http
            .get(format!("{GRAPH}/shares/{share_id}/driveItem"))
            .header("Prefer", "redeemSharingLinkIfNecessary");
        let rb = self.authed(rb, creds)?;
        let resp = self.send(rb).await?;
        let item = resp.json::<DItem>().await.map_err(|e| network_error(&e))?;
        Ok(to_item(item, Vec::new(), None))
    }

    async fn list_children(
        &self,
        folder: &RemoteItem,
        page_token: Option<&str>,
        creds: &Creds,
    ) -> Result<Page, ProviderError> {
        let url = match page_token {
            // Only follow continuation links that point back at Graph, so a
            // tampered token can never send the access token elsewhere.
            Some(next) if next.starts_with(&format!("{GRAPH}/")) => next.to_string(),
            Some(_) => return Err(ProviderError::Invalid("unexpected page link".into())),
            None => {
                let drive = folder
                    .drive_id
                    .as_deref()
                    .ok_or_else(|| ProviderError::Invalid("missing drive id".into()))?;
                format!(
                    "{GRAPH}/drives/{drive}/items/{}/children?$top=200&$expand=thumbnails",
                    folder.id
                )
            }
        };
        let list = match self.list_page(&url, creds).await {
            // Some SharePoint libraries reject $expand=thumbnails.
            Err(ProviderError::Invalid(_)) if page_token.is_none() => {
                let plain = url.replace("&$expand=thumbnails", "");
                self.list_page(&plain, creds).await?
            }
            other => other?,
        };
        let child_path = folder.child_path();
        let items = list
            .value
            .into_iter()
            .map(|d| {
                let mut item = to_item(d, child_path.clone(), Some(folder.id.clone()));
                if item.drive_id.is_none() {
                    item.drive_id = folder.drive_id.clone();
                }
                item
            })
            .collect();
        Ok(Page {
            items,
            next_page_token: list.next_link,
        })
    }

    async fn download_source(&self, file: &RemoteRef, creds: &Creds) -> Result<DownloadSource, ProviderError> {
        let item = self.get_item(file.drive_id.as_deref(), &file.id, creds).await?;
        let url = item.download_url.clone().ok_or_else(|| {
            ProviderError::AccessDenied("Microsoft didn't provide a download link for this file.".into())
        })?;
        let size = item.size;
        let version = item.c_tag.clone().or_else(|| item.e_tag.clone());
        Ok(DownloadSource {
            // Pre-authenticated URL: no Authorization header is sent to it.
            url,
            headers: Vec::new(),
            size,
            version,
            supports_range: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_graph_item_json() {
        let json = r#"{
            "id": "01ABC",
            "name": "Clip_001.MOV",
            "size": 4000000000,
            "eTag": "e1",
            "cTag": "c1",
            "file": {"mimeType": "video/quicktime", "hashes": {"quickXorHash": "AAAA", "sha256Hash": "ABCDEF"}},
            "parentReference": {"driveId": "b!drive"},
            "@microsoft.graph.downloadUrl": "https://example.sharepoint.com/download?x=1"
        }"#;
        let d: DItem = serde_json::from_str(json).unwrap();
        assert_eq!(d.download_url.as_deref(), Some("https://example.sharepoint.com/download?x=1"));
        let item = to_item(d, vec!["Shoot".into()], None);
        assert_eq!(item.size, Some(4_000_000_000));
        assert_eq!(item.drive_id.as_deref(), Some("b!drive"));
        assert_eq!(item.version.as_deref(), Some("c1"));
        let ck = item.checksum.unwrap();
        assert_eq!(ck.kind, ChecksumKind::Sha256);
        assert_eq!(ck.value, "abcdef");
    }

    #[test]
    fn folders_and_notebooks() {
        let folder: DItem = serde_json::from_str(
            r#"{"id":"1","name":"Footage","folder":{"childCount":12},"size":99,"parentReference":{"driveId":"d"}}"#,
        )
        .unwrap();
        let item = to_item(folder, vec![], None);
        assert!(item.is_folder);
        assert_eq!(item.child_count, Some(12));
        assert_eq!(item.size, None);
        let nb: DItem = serde_json::from_str(r#"{"id":"2","name":"Notes","package":{"type":"oneNote"}}"#).unwrap();
        let item = to_item(nb, vec![], None);
        assert!(!item.downloadable);
        assert!(item.note.unwrap().contains("OneNote"));
    }
}
