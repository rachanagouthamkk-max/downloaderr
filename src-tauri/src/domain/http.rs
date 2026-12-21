//! Small HTTP helpers shared by the providers and the transfer engine.

use std::time::Duration;

/// Parses `Content-Range: bytes 100-199/1000` into (start, end, total).
/// A total of `*` (unknown) returns `None` for the total.
pub fn parse_content_range(value: &str) -> Option<(u64, u64, Option<u64>)> {
    let v = value.trim();
    let rest = v.strip_prefix("bytes")?.trim_start();
    let (range, total) = rest.split_once('/')?;
    let (start, end) = range.trim().split_once('-')?;
    let start: u64 = start.trim().parse().ok()?;
    let end: u64 = end.trim().parse().ok()?;
    if end < start {
        return None;
    }
    let total = match total.trim() {
        "*" => None,
        t => Some(t.parse().ok()?),
    };
    Some((start, end, total))
}

/// `Retry-After` in seconds (HTTP-date values are ignored: providers send
/// seconds). Capped at one hour.
pub fn parse_retry_after(value: &str) -> Option<Duration> {
    let secs: u64 = value.trim().parse().ok()?;
    Some(Duration::from_secs(secs.min(3600)))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Forbidden {
    RateLimited,
    QuotaExceeded,
    DownloadDisabled,
    AccessDenied,
}

/// Interprets a 403 response body from Google Drive or Microsoft Graph.
pub fn classify_forbidden(body: &str) -> Forbidden {
    let b = body.to_ascii_lowercase();
    if b.contains("ratelimitexceeded")
        || b.contains("userratelimitexceeded")
        || b.contains("activitylimitreached")
        || b.contains("throttl")
    {
        Forbidden::RateLimited
    } else if b.contains("downloadquotaexceeded") || b.contains("quotaexceeded") {
        Forbidden::QuotaExceeded
    } else if b.contains("cannotdownloadfile") || b.contains("cannotcopyfile") {
        Forbidden::DownloadDisabled
    } else {
        Forbidden::AccessDenied
    }
}

/// application/x-www-form-urlencoded / query component encoding.
pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding.
pub fn base64_std(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(B64[((n >> 18) & 63) as usize] as char);
        out.push(B64[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { B64[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64[(n & 63) as usize] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_range() {
        assert_eq!(parse_content_range("bytes 100-199/1000"), Some((100, 199, Some(1000))));
        assert_eq!(parse_content_range("bytes 0-0/*"), Some((0, 0, None)));
        assert_eq!(parse_content_range("bytes 5-1/10"), None);
        assert_eq!(parse_content_range("items 1-2/3"), None);
        assert_eq!(parse_content_range("bytes */1000"), None);
    }

    #[test]
    fn retry_after() {
        assert_eq!(parse_retry_after("120"), Some(Duration::from_secs(120)));
        assert_eq!(parse_retry_after("99999"), Some(Duration::from_secs(3600)));
        assert_eq!(parse_retry_after("Wed, 21 Oct 2015 07:28:00 GMT"), None);
    }

    #[test]
    fn forbidden_bodies() {
        assert_eq!(
            classify_forbidden(r#"{"error":{"errors":[{"reason":"userRateLimitExceeded"}]}}"#),
            Forbidden::RateLimited
        );
        assert_eq!(
            classify_forbidden(r#"{"error":{"errors":[{"reason":"downloadQuotaExceeded"}]}}"#),
            Forbidden::QuotaExceeded
        );
        assert_eq!(
            classify_forbidden(r#"{"error":{"errors":[{"reason":"cannotDownloadFile"}]}}"#),
            Forbidden::DownloadDisabled
        );
        assert_eq!(classify_forbidden("nope"), Forbidden::AccessDenied);
    }

    #[test]
    fn encoders() {
        assert_eq!(url_encode("a b&c=d/é"), "a%20b%26c%3Dd%2F%C3%A9");
        assert_eq!(hex_lower(&[0, 15, 255]), "000fff");
        assert_eq!(base64_std(b""), "");
        assert_eq!(base64_std(b"f"), "Zg==");
        assert_eq!(base64_std(b"fo"), "Zm8=");
        assert_eq!(base64_std(b"foo"), "Zm9v");
        assert_eq!(base64_std(&[0xfb, 0xff, 0xfe]), "+//+");
    }
}
