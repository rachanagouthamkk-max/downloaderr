//! Google Drive (Drive API v3).
//!
//! * Signed-in access uses the user's OAuth token (scope `drive.readonly`).
//! * Public "anyone with the link" items can be read without signing in when
//!   a Google API key is configured.
//! * Shared drives are supported via `supportsAllDrives`.
//! * Links with a resource key send the `X-Goog-Drive-Resource-Keys` header.
//! * Google Docs/Sheets/Slides have no original binary, so they are exported
//!   to the matching Microsoft Office format.

use std::sync::{Arc, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use reqwest::{Client, RequestBuilder, Response, Url};
use serde::Deserialize;

use super::{network_error, retry_after, CloudProvider, Creds, DownloadSource, Page, ProviderError, RemoteItem, RemoteRef};
use crate::domain::http::{classify_forbidden, Forbidden};
use crate::domain::links::LinkTarget;
use crate::domain::status::ProviderKind;
use crate::model::{Checksum, ChecksumKind};

const API: &str = "https://www.googleapis.com/drive/v3";
const FOLDER_MIME: &str = "application/vnd.google-apps.folder";
const SHORTCUT_MIME: &str = "application/vnd.google-apps.shortcut";
const GOOGLE_APPS_PREFIX: &str = "application/vnd.google-apps.";
const ITEM_FIELDS: &str = "id,name,mimeType,size,md5Checksum,headRevisionId,modifiedTime,thumbnailLink,\
resourceKey,driveId,capabilities/canDownload,shortcutDetails";
const RESOURCE_KEY_HEADER: &str = "X-Goog-Drive-Resource-Keys";

pub struct GoogleDrive {
    http: Client,
    /// Optional API key for public links; shared with Settings so a newly
    /// saved key takes effect without restarting.
    api_key: Arc<RwLock<Option<String>>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GFile {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    mime_type: String,
    size: Option<String>,
    md5_checksum: Option<String>,
    head_revision_id: Option<String>,
    modified_time: Option<String>,
    thumbnail_link: Option<String>,
    resource_key: Option<String>,
    drive_id: Option<String>,
    capabilities: Option<GCaps>,
    shortcut_details: Option<GShortcut>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GCaps {
    can_download: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GShortcut {
    target_id: Option<String>,
    target_resource_key: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GList {
    next_page_token: Option<String>,
    #[serde(default)]
    files: Vec<GFile>,
}

/// Office export format for Google Workspace documents.
fn export_for(mime: &str) -> Option<(&'static str, &'static str)> {
    match mime {
        "application/vnd.google-apps.document" => Some((
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            "docx",
        )),
        "application/vnd.google-apps.spreadsheet" => Some((
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            "xlsx",
        )),
        "application/vnd.google-apps.presentation" => Some((
            "application/vnd.openxmlformats-officedocument.presentationml.presentation",
            "pptx",
        )),
        "application/vnd.google-apps.drawing" => Some(("image/png", "png")),
        _ => None,
    }
}

fn version_of(f: &GFile) -> Option<String> {
    f.head_revision_id
        .clone()
        .or_else(|| f.md5_checksum.clone())
        .or_else(|| f.modified_time.clone())
}

fn to_item(f: GFile, path: Vec<String>, parent_id: Option<String>) -> RemoteItem {
    let is_folder = f.mime_type == FOLDER_MIME;
    let is_workspace = f.mime_type.starts_with(GOOGLE_APPS_PREFIX) && !is_folder;
    let export = if is_workspace { export_for(&f.mime_type) } else { None };
    let can_download = f.capabilities.as_ref().and_then(|c| c.can_download).unwrap_or(true);
    let downloadable = !is_folder && can_download && (!is_workspace || export.is_some());

    let mut name = f.name.clone();
    let mut note = None;
    if let Some((_, ext)) = export {
        let suffix = format!(".{ext}");
        if !name.to_ascii_lowercase().ends_with(&suffix) {
            name.push_str(&suffix);
        }
        note = Some(format!("Exported as .{ext}"));
    } else if !is_folder && !downloadable {
        note = Some(if !can_download {
            "The owner has turned off downloading".to_string()
        } else {
            "This Google item can't be downloaded".to_string()
        });
    }

    let version = version_of(&f);
    RemoteItem {
        id: f.id,
        drive_id: f.drive_id,
        resource_key: f.resource_key,
        name,
        is_folder,
        mime_type: Some(match export {
            Some((m, _)) => m.to_string(),
            None => f.mime_type,
        }),
        size: if export.is_some() {
            None
        } else {
            f.size.as_deref().and_then(|s| s.parse().ok())
        },
        path,
        parent_id,
        thumbnail: f.thumbnail_link,
        checksum: f.md5_checksum.map(|v| Checksum {
            kind: ChecksumKind::Md5,
            value: v,
        }),
        version,
        export_mime: export.map(|(m, _)| m.to_string()),
        downloadable,
        note,
        modified: f.modified_time,
        child_count: None,
    }
}

fn map_status(status: u16, body: &str, ra: Option<Duration>, authed: bool) -> ProviderError {
    match status {
        401 => ProviderError::AuthRequired,
        403 => match classify_forbidden(body) {
            Forbidden::RateLimited => ProviderError::RateLimited { retry_after: ra },
            Forbidden::QuotaExceeded => ProviderError::QuotaExceeded(
                "Google Drive's download limit for this file has been reached. Try again later \
                 (Google resets these limits within 24 hours)."
                    .into(),
            ),
            Forbidden::DownloadDisabled => {
                ProviderError::AccessDenied("The owner has turned off downloading for this file.".into())
            }
            Forbidden::AccessDenied => {
                if authed {
                    ProviderError::AccessDenied(
                        "Your Google account doesn't have access to this item. Ask the owner to share it with you."
                            .into(),
                    )
                } else {
                    ProviderError::AuthRequired
                }
            }
        },
        404 => ProviderError::NotFound,
        429 => ProviderError::RateLimited { retry_after: ra },
        500..=599 => ProviderError::Unavailable(format!("HTTP {status}")),
        _ => ProviderError::Invalid(format!("HTTP {status}")),
    }
}

impl GoogleDrive {
    pub fn new(http: Client, api_key: Option<String>) -> Self {
        Self::with_key_slot(http, Arc::new(RwLock::new(api_key)))
    }

    pub fn with_key_slot(http: Client, api_key: Arc<RwLock<Option<String>>>) -> Self {
        GoogleDrive { http, api_key }
    }

    fn api_key(&self) -> Option<String> {
        self.api_key
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .filter(|k| !k.trim().is_empty())
    }

    fn authorize(&self, rb: RequestBuilder, creds: &Creds) -> RequestBuilder {
        if let Some(t) = &creds.token {
            rb.bearer_auth(t)
        } else if let Some(k) = self.api_key() {
            rb.query(&[("key", k.as_str())])
        } else {
            rb
        }
    }

    async fn send(&self, rb: RequestBuilder, creds: &Creds) -> Result<Response, ProviderError> {
        let resp = rb.send().await.map_err(|e| network_error(&e))?;
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        let ra = retry_after(resp.headers());
        let body = resp.text().await.unwrap_or_default();
        Err(map_status(status.as_u16(), &body, ra, creds.token.is_some()))
    }

    async fn get_file(&self, id: &str, resource_key: Option<&str>, creds: &Creds) -> Result<GFile, ProviderError> {
        let rb = self
            .http
            .get(format!("{API}/files/{id}"))
            .query(&[("fields", ITEM_FIELDS), ("supportsAllDrives", "true")]);
        let mut rb = self.authorize(rb, creds);
        if let Some(k) = resource_key {
            rb = rb.header(RESOURCE_KEY_HEADER, format!("{id}/{k}"));
        }
        let resp = self.send(rb, creds).await?;
        resp.json::<GFile>().await.map_err(|e| network_error(&e))
    }

    /// Follows a Drive shortcut to its target.
    async fn follow_shortcut(&self, f: GFile, creds: &Creds) -> Result<GFile, ProviderError> {
        if f.mime_type != SHORTCUT_MIME {
            return Ok(f);
        }
        let target = f
            .shortcut_details
            .as_ref()
            .and_then(|s| s.target_id.clone().map(|id| (id, s.target_resource_key.clone())));
        match target {
            Some((id, rk)) => self.get_file(&id, rk.as_deref(), creds).await,
            None => Ok(f),
        }
    }
}

#[async_trait]
impl CloudProvider for GoogleDrive {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Google
    }

    fn supports_anonymous(&self) -> bool {
        self.api_key().is_some()
    }

    async fn resolve(&self, target: &LinkTarget, creds: &Creds) -> Result<RemoteItem, ProviderError> {
        let LinkTarget::Google { id, resource_key, .. } = target else {
            return Err(ProviderError::Invalid("not a Google Drive link".into()));
        };
        let mut f = self.get_file(id, resource_key.as_deref(), creds).await?;
        if f.resource_key.is_none() {
            f.resource_key = resource_key.clone();
        }
        let f = self.follow_shortcut(f, creds).await?;
        Ok(to_item(f, Vec::new(), None))
    }

    async fn list_children(
        &self,
        folder: &RemoteItem,
        page_token: Option<&str>,
        creds: &Creds,
    ) -> Result<Page, ProviderError> {
        let mut params: Vec<(&str, String)> = vec![
            ("q", format!("'{}' in parents and trashed = false", folder.id)),
            ("fields", format!("nextPageToken,files({ITEM_FIELDS})")),
            ("pageSize", "200".to_string()),
            ("supportsAllDrives", "true".to_string()),
            ("includeItemsFromAllDrives", "true".to_string()),
            ("orderBy", "folder,name_natural".to_string()),
        ];
        if let Some(t) = page_token {
            params.push(("pageToken", t.to_string()));
        }
        let rb = self.http.get(format!("{API}/files")).query(&params);
        let mut rb = self.authorize(rb, creds);
        if let Some(k) = &folder.resource_key {
            rb = rb.header(RESOURCE_KEY_HEADER, format!("{}/{}", folder.id, k));
        }
        let resp = self.send(rb, creds).await?;
        let list = resp.json::<GList>().await.map_err(|e| network_error(&e))?;

        let child_path = folder.child_path();
        let mut items = Vec::with_capacity(list.files.len());
        for f in list.files {
            let f = if f.mime_type == SHORTCUT_MIME {
                match self.follow_shortcut(f, creds).await {
                    Ok(t) => t,
                    Err(e) if e.is_access() => continue,
                    Err(e) => return Err(e),
                }
            } else {
                f
            };
            items.push(to_item(f, child_path.clone(), Some(folder.id.clone())));
        }
        Ok(Page {
            items,
            next_page_token: list.next_page_token,
        })
    }

    async fn download_source(&self, file: &RemoteRef, creds: &Creds) -> Result<DownloadSource, ProviderError> {
        let meta = self.get_file(&file.id, file.resource_key.as_deref(), creds).await?;
        let mut headers = Vec::new();
        if let Some(t) = &creds.token {
            headers.push(("Authorization".to_string(), format!("Bearer {t}")));
        }
        if let Some(rk) = &file.resource_key {
            headers.push((RESOURCE_KEY_HEADER.to_string(), format!("{}/{}", file.id, rk)));
        }
        let anon_key = if creds.token.is_none() { self.api_key() } else { None };
        let version = version_of(&meta);

        if let Some(export) = &file.export_mime {
            let mut url = Url::parse(&format!("{API}/files/{}/export", file.id))
                .map_err(|e| ProviderError::Invalid(e.to_string()))?;
            url.query_pairs_mut().append_pair("mimeType", export);
            if let Some(k) = &anon_key {
                url.query_pairs_mut().append_pair("key", k);
            }
            return Ok(DownloadSource {
                url: url.to_string(),
                headers,
                size: None,
                version,
                supports_range: false,
            });
        }

        if meta.capabilities.as_ref().and_then(|c| c.can_download) == Some(false) {
            return Err(ProviderError::AccessDenied(
                "The owner has turned off downloading for this file.".into(),
            ));
        }
        let mut url = Url::parse(&format!("{API}/files/{}", file.id))
            .map_err(|e| ProviderError::Invalid(e.to_string()))?;
        url.query_pairs_mut()
            .append_pair("alt", "media")
            .append_pair("supportsAllDrives", "true");
        if let Some(k) = &anon_key {
            url.query_pairs_mut().append_pair("key", k);
        }
        Ok(DownloadSource {
            url: url.to_string(),
            headers,
            size: meta.size.as_deref().and_then(|s| s.parse().ok()),
            version,
            supports_range: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gfile(mime: &str) -> GFile {
        GFile {
            id: "abc".into(),
            name: "Report".into(),
            mime_type: mime.into(),
            size: Some("1234".into()),
            md5_checksum: Some("d41d8cd98f00b204e9800998ecf8427e".into()),
            head_revision_id: Some("rev1".into()),
            modified_time: Some("2026-01-01T00:00:00Z".into()),
            thumbnail_link: None,
            resource_key: None,
            drive_id: None,
            capabilities: None,
            shortcut_details: None,
        }
    }

    #[test]
    fn binary_files_keep_original_format() {
        let item = to_item(gfile("video/quicktime"), vec!["Project".into()], Some("p".into()));
        assert!(item.downloadable);
        assert_eq!(item.size, Some(1234));
        assert_eq!(item.export_mime, None);
        assert_eq!(item.name, "Report");
        assert_eq!(item.version.as_deref(), Some("rev1"));
        assert_eq!(item.checksum.unwrap().kind, ChecksumKind::Md5);
    }

    #[test]
    fn google_docs_are_exported() {
        let item = to_item(gfile("application/vnd.google-apps.document"), vec![], None);
        assert!(item.downloadable);
        assert_eq!(item.name, "Report.docx");
        assert!(item.export_mime.unwrap().contains("wordprocessingml"));
        assert_eq!(item.size, None);
    }

    #[test]
    fn forms_are_not_downloadable() {
        let item = to_item(gfile("application/vnd.google-apps.form"), vec![], None);
        assert!(!item.downloadable);
        assert!(item.note.is_some());
    }

    #[test]
    fn folders_are_detected() {
        let item = to_item(gfile(FOLDER_MIME), vec![], None);
        assert!(item.is_folder);
        assert!(!item.downloadable);
    }

    #[test]
    fn status_mapping() {
        assert_eq!(map_status(401, "", None, true), ProviderError::AuthRequired);
        assert_eq!(map_status(403, "", None, false), ProviderError::AuthRequired);
        assert!(matches!(map_status(403, "", None, true), ProviderError::AccessDenied(_)));
        assert!(matches!(
            map_status(403, "userRateLimitExceeded", None, true),
            ProviderError::RateLimited { .. }
        ));
        assert_eq!(map_status(404, "", None, true), ProviderError::NotFound);
        assert!(matches!(map_status(503, "", None, true), ProviderError::Unavailable(_)));
    }
}
