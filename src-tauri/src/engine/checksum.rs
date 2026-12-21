//! Verifies a downloaded file against the checksum reported by the provider.

use std::io::{self, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use sha2::Digest;

use crate::domain::http::{base64_std, hex_lower};
use crate::domain::quickxor::QuickXorHash;
use crate::model::{Checksum, ChecksumKind};

const BUF: usize = 1 << 20;

fn feed(path: &Path, abort: &AtomicBool, mut update: impl FnMut(&[u8])) -> io::Result<()> {
    let mut f = std::fs::File::open(path)?;
    let mut buf = vec![0u8; BUF];
    loop {
        if abort.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "verification stopped"));
        }
        let n = f.read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        update(&buf[..n]);
    }
}

fn digest_hex<D: Digest>(path: &Path, abort: &AtomicBool) -> io::Result<String> {
    let mut h = D::new();
    feed(path, abort, |chunk| h.update(chunk))?;
    Ok(hex_lower(&h.finalize()))
}

/// True when the file matches. Runs on a blocking thread.
pub fn file_matches(path: &Path, expected: &Checksum, abort: &AtomicBool) -> io::Result<bool> {
    match expected.kind {
        ChecksumKind::Md5 => Ok(digest_hex::<md5::Md5>(path, abort)?.eq_ignore_ascii_case(&expected.value)),
        ChecksumKind::Sha1 => Ok(digest_hex::<sha1::Sha1>(path, abort)?.eq_ignore_ascii_case(&expected.value)),
        ChecksumKind::Sha256 => {
            Ok(digest_hex::<sha2::Sha256>(path, abort)?.eq_ignore_ascii_case(&expected.value))
        }
        ChecksumKind::QuickXor => {
            let mut h = QuickXorHash::new();
            feed(path, abort, |chunk| h.update(chunk))?;
            Ok(base64_std(&h.finalize()) == expected.value.trim())
        }
    }
}
