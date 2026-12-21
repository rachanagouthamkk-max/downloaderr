//! Detects the cloud provider of a pasted link and extracts the identifiers
//! the provider APIs need. Private links are never logged.

use super::status::ProviderKind;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    Google {
        id: String,
        resource_key: Option<String>,
        /// The URL shape says this is a folder (drive/folders/...).
        folder_hint: bool,
    },
    OneDrive {
        /// The full sharing URL, as required by the Graph `/shares` API.
        share_url: String,
    },
}

impl LinkTarget {
    pub fn provider(&self) -> ProviderKind {
        match self {
            LinkTarget::Google { .. } => ProviderKind::Google,
            LinkTarget::OneDrive { .. } => ProviderKind::OneDrive,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkError {
    Empty,
    NotALink,
    Unsupported,
    MissingId,
}

impl LinkError {
    pub fn message(&self) -> &'static str {
        match self {
            LinkError::Empty => "Paste a Google Drive or OneDrive link.",
            LinkError::NotALink => "That doesn't look like a link.",
            LinkError::Unsupported => "Only Google Drive and OneDrive links are supported.",
            LinkError::MissingId => "This link doesn't point to a specific file or folder.",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedUrl {
    pub scheme: String,
    pub host: String,
    pub path_segments: Vec<String>,
    pub query: Vec<(String, String)>,
    pub fragment: Option<String>,
}

impl ParsedUrl {
    pub fn query_value(&self, key: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub fn percent_decode(s: &str, plus_as_space: bool) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                match (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    (Some(h), Some(l)) => {
                        out.push(h * 16 + l);
                        i += 3;
                        continue;
                    }
                    _ => out.push(b'%'),
                }
            }
            b'+' if plus_as_space => out.push(b' '),
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Minimal URL parser for http(s) links. Accepts links without a scheme.
pub fn parse_url(input: &str) -> Option<ParsedUrl> {
    let s = input.trim().trim_matches(|c| c == '<' || c == '>' || c == '"' || c == '\'');
    if s.is_empty() || s.chars().any(|c| c.is_whitespace()) {
        return None;
    }
    let (scheme, rest) = match s.find("://") {
        Some(i) => (s[..i].to_ascii_lowercase(), &s[i + 3..]),
        None => ("https".to_string(), s),
    };
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let (rest, fragment) = match rest.find('#') {
        Some(i) => (&rest[..i], Some(rest[i + 1..].to_string())),
        None => (rest, None),
    };
    let authority_end = rest.find(['/', '?']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let after = &rest[authority_end..];
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = host_port.split(':').next().unwrap_or("").to_ascii_lowercase();
    if host.is_empty() || !host.contains('.') {
        return None;
    }
    let (path, query) = match after.find('?') {
        Some(i) => (&after[..i], &after[i + 1..]),
        None => (after, ""),
    };
    let path_segments = path
        .split('/')
        .filter(|seg| !seg.is_empty())
        .map(|seg| percent_decode(seg, false))
        .collect();
    let query = query
        .split('&')
        .filter(|kv| !kv.is_empty())
        .map(|kv| match kv.find('=') {
            Some(i) => (percent_decode(&kv[..i], true), percent_decode(&kv[i + 1..], true)),
            None => (percent_decode(kv, true), String::new()),
        })
        .collect();
    Some(ParsedUrl {
        scheme,
        host,
        path_segments,
        query,
        fragment,
    })
}

fn is_drive_id(s: &str) -> bool {
    s.len() >= 10 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn is_google_host(host: &str) -> bool {
    matches!(
        host,
        "drive.google.com" | "docs.google.com" | "drive.usercontent.google.com"
    )
}

fn is_onedrive_host(host: &str) -> bool {
    host == "1drv.ms"
        || host == "onedrive.live.com"
        || host == "onedrive.cloud.microsoft"
        || host.ends_with(".sharepoint.com")
}

fn parse_google(u: &ParsedUrl) -> Result<LinkTarget, LinkError> {
    let segs: Vec<&str> = u.path_segments.iter().map(|s| s.as_str()).collect();
    let resource_key = u.query_value("resourcekey").map(|s| s.to_string());

    // .../folders/{id}
    if let Some(pos) = segs.iter().position(|s| *s == "folders") {
        if let Some(id) = segs.get(pos + 1) {
            if is_drive_id(id) {
                return Ok(LinkTarget::Google {
                    id: id.to_string(),
                    resource_key,
                    folder_hint: true,
                });
            }
        }
    }
    // /file/d/{id}, /document/d/{id}, /spreadsheets/u/0/d/{id}, ...
    if let Some(pos) = segs.iter().position(|s| *s == "d") {
        if let Some(id) = segs.get(pos + 1) {
            if is_drive_id(id) {
                return Ok(LinkTarget::Google {
                    id: id.to_string(),
                    resource_key,
                    folder_hint: false,
                });
            }
        }
    }
    // /open?id=, /uc?id=, /download?id=
    if let Some(id) = u.query_value("id") {
        if is_drive_id(id) {
            return Ok(LinkTarget::Google {
                id: id.to_string(),
                resource_key,
                folder_hint: false,
            });
        }
    }
    Err(LinkError::MissingId)
}

/// Detects the provider and the identifiers inside a pasted link.
pub fn detect(link: &str) -> Result<LinkTarget, LinkError> {
    let trimmed = link.trim();
    if trimmed.is_empty() {
        return Err(LinkError::Empty);
    }
    let u = parse_url(trimmed).ok_or(LinkError::NotALink)?;
    if is_google_host(&u.host) {
        return parse_google(&u);
    }
    if is_onedrive_host(&u.host) {
        if u.path_segments.is_empty() && u.query.is_empty() {
            return Err(LinkError::MissingId);
        }
        let share_url = if trimmed.contains("://") {
            trimmed.to_string()
        } else {
            format!("https://{trimmed}")
        };
        return Ok(LinkTarget::OneDrive { share_url });
    }
    Err(LinkError::Unsupported)
}

const B64URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Base64url without padding.
pub fn base64url_nopad(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(B64URL[((n >> 18) & 63) as usize] as char);
        out.push(B64URL[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64URL[((n >> 6) & 63) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(B64URL[(n & 63) as usize] as char);
        }
    }
    out
}

/// Encodes a sharing URL for Microsoft Graph's `/shares/{shareId}` API.
pub fn onedrive_share_id(share_url: &str) -> String {
    format!("u!{}", base64url_nopad(share_url.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn google(link: &str) -> (String, Option<String>, bool) {
        match detect(link).unwrap() {
            LinkTarget::Google {
                id,
                resource_key,
                folder_hint,
            } => (id, resource_key, folder_hint),
            other => panic!("expected google, got {other:?}"),
        }
    }

    #[test]
    fn google_file_links() {
        let (id, rk, folder) =
            google("https://drive.google.com/file/d/1AbCdEfGhIjKlMnOp_q-rs/view?usp=sharing");
        assert_eq!(id, "1AbCdEfGhIjKlMnOp_q-rs");
        assert_eq!(rk, None);
        assert!(!folder);
        let (id, _, _) = google("https://drive.google.com/open?id=1AbCdEfGhIjKlMnOp");
        assert_eq!(id, "1AbCdEfGhIjKlMnOp");
        let (id, _, _) = google("https://drive.google.com/uc?export=download&id=1AbCdEfGhIjKlMnOp");
        assert_eq!(id, "1AbCdEfGhIjKlMnOp");
        let (id, _, _) = google("https://docs.google.com/document/d/1DocIdDocIdDocId/edit");
        assert_eq!(id, "1DocIdDocIdDocId");
        let (id, _, _) = google("https://docs.google.com/spreadsheets/u/0/d/1SheetIdSheetId/edit#gid=0");
        assert_eq!(id, "1SheetIdSheetId");
        let (id, _, _) = google("drive.google.com/file/d/1NoSchemeNoScheme/view");
        assert_eq!(id, "1NoSchemeNoScheme");
    }

    #[test]
    fn google_folder_links() {
        let (id, rk, folder) = google(
            "https://drive.google.com/drive/folders/0B_folderIdFolderId?resourcekey=0-AbCd&usp=sharing",
        );
        assert_eq!(id, "0B_folderIdFolderId");
        assert_eq!(rk.as_deref(), Some("0-AbCd"));
        assert!(folder);
        let (id, _, folder) = google("https://drive.google.com/drive/u/1/folders/1FolderFolderFolder");
        assert_eq!(id, "1FolderFolderFolder");
        assert!(folder);
        let (id, _, _) = google("https://drive.google.com/drive/mobile/folders/1MobileFolderId");
        assert_eq!(id, "1MobileFolderId");
    }

    #[test]
    fn onedrive_links() {
        for link in [
            "https://1drv.ms/f/s!AbCdEfGhIjKlMn",
            "https://1drv.ms/u/c/abc123/EXAMPLE",
            "https://onedrive.live.com/?redeem=aHR0cHM6Ly8xZHJ2&id=ABC%21123",
            "https://contoso-my.sharepoint.com/:v:/g/personal/user_contoso_com/EaBcD?e=xyz",
            "https://contoso.sharepoint.com/:f:/s/Marketing/EaBcD",
        ] {
            match detect(link).unwrap() {
                LinkTarget::OneDrive { share_url } => assert_eq!(share_url, link),
                other => panic!("expected onedrive, got {other:?}"),
            }
        }
    }

    #[test]
    fn rejects_bad_links() {
        assert_eq!(detect("   "), Err(LinkError::Empty));
        assert_eq!(detect("hello world"), Err(LinkError::NotALink));
        assert_eq!(detect("ftp://drive.google.com/file/d/abcdefghijk"), Err(LinkError::NotALink));
        assert_eq!(detect("https://dropbox.com/s/abc"), Err(LinkError::Unsupported));
        assert_eq!(detect("https://drive.google.com/drive/my-drive"), Err(LinkError::MissingId));
        assert_eq!(detect("https://1drv.ms"), Err(LinkError::MissingId));
        assert_eq!(detect("https://evil.com/drive.google.com/file/d/abcdefghijk"), Err(LinkError::Unsupported));
        assert_eq!(
            detect("https://drive.google.com.evil.com/file/d/abcdefghijk"),
            Err(LinkError::Unsupported)
        );
    }

    #[test]
    fn base64url_vectors() {
        assert_eq!(base64url_nopad(b""), "");
        assert_eq!(base64url_nopad(b"f"), "Zg");
        assert_eq!(base64url_nopad(b"fo"), "Zm8");
        assert_eq!(base64url_nopad(b"foo"), "Zm9v");
        assert_eq!(base64url_nopad(b"foob"), "Zm9vYg");
        assert_eq!(base64url_nopad(b"fooba"), "Zm9vYmE");
        assert_eq!(base64url_nopad(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64url_nopad(&[0xfb, 0xff]), "-_8");
    }

    #[test]
    fn share_id_matches_microsoft_docs_example() {
        let url = "https://onedrive.live.com/redir?resid=1231244193912!12&authKey=1201919!12921!1";
        assert_eq!(
            onedrive_share_id(url),
            "u!aHR0cHM6Ly9vbmVkcml2ZS5saXZlLmNvbS9yZWRpcj9yZXNpZD0xMjMxMjQ0MTkzOTEyITEyJmF1dGhLZXk9MTIwMTkxOSExMjkyMSEx"
        );
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decode("a%20b%2Fc", false), "a b/c");
        assert_eq!(percent_decode("a+b", true), "a b");
        assert_eq!(percent_decode("100%", false), "100%");
        assert_eq!(percent_decode("%zz", false), "%zz");
    }
}
