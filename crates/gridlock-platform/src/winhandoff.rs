//! How the unprivileged Windows UI and the elevated helper hand data to each
//! other (UAC passes neither stdin nor stdout). Pure rules, compiled and
//! tested on every OS; the Win32 side is `windows::helper_client`.
//!
//! * **Answers**: `ProgramData\GridLock\helper\answer-<nonce>.json`, one file
//!   per request, admin-written, carrying the request's nonce
//!   (`gridlock_core::protocol::{encode_answer, decode_answer}`).
//! * **VPN config import**: the UI writes `%LOCALAPPDATA%\GridLock\import\
//!   <sha256>.conf` and keeps it open without write/delete sharing until the
//!   helper exits; the helper opens it once without following a final
//!   reparse point, checks by handle that it is a plain single-link file at
//!   exactly that path, reads it from that handle and compares the digest
//!   from the request. The helper never deletes it; the UI does, on every
//!   path.

use std::time::Duration;

/// Answers older than this are removed by the next helper run.
pub const ANSWER_MAX_AGE: Duration = Duration::from_secs(3600);

pub fn answer_file_name(nonce: &str) -> String {
    format!("answer-{nonce}.json")
}

/// `answer-<nonce>.json`, the only names the helper ever prunes.
pub fn is_answer_file(name: &str) -> bool {
    name.strip_prefix("answer-").and_then(|r| r.strip_suffix(".json")).is_some_and(gridlock_core::protocol::valid_nonce)
}

pub fn import_file_name(sha256: &str) -> Option<String> {
    gridlock_core::protocol::valid_sha256(sha256).then(|| format!("{sha256}.conf"))
}

/// `GetFinalPathNameByHandleW` output (`\\?\C:\…`) names exactly
/// `expected` (a drive path). Case-insensitive, like NTFS; a network path
/// (`\\?\UNC\…`) or anything after a redirect never matches.
pub fn same_final_path(final_path: &str, expected: &str) -> bool {
    let f = final_path.strip_prefix("\\\\?\\").unwrap_or(final_path);
    if f.to_ascii_lowercase().starts_with("unc\\") || expected.starts_with("\\\\") {
        return false;
    }
    let norm = |s: &str| s.trim_end_matches('\\').replace('/', "\\").to_lowercase();
    !f.is_empty() && norm(f) == norm(expected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answer_names() {
        let n = "0123456789abcdef0123456789abcdef";
        assert!(is_answer_file(&answer_file_name(n)));
        for bad in ["last-response.json", "answer-.json", "answer-xyz.json", "snapshots.json", "answer-0123.json.tmp"] {
            assert!(!is_answer_file(bad), "{bad}");
        }
    }

    #[test]
    fn import_file_is_named_by_digest_only() {
        assert_eq!(import_file_name(&"ab".repeat(32)).unwrap(), format!("{}.conf", "ab".repeat(32)));
        assert!(import_file_name("pending").is_none());
        assert!(import_file_name("..\\x").is_none());
    }

    /// Finding 2: a junction or object-manager link that redirects the
    /// import file anywhere else is refused, because the handle's real path
    /// no longer equals the expected one.
    #[test]
    fn final_path_must_be_the_expected_file() {
        let want = "C:\\Users\\u\\AppData\\Local\\GridLock\\import\\a.conf";
        assert!(same_final_path("\\\\?\\C:\\Users\\u\\AppData\\Local\\GridLock\\import\\a.conf", want));
        assert!(same_final_path("\\\\?\\c:\\users\\U\\appdata\\local\\gridlock\\IMPORT\\A.conf", want));
        assert!(!same_final_path("\\\\?\\C:\\Windows\\System32\\config\\SAM", want));
        assert!(!same_final_path("\\\\?\\C:\\Users\\u\\AppData\\Local\\GridLock\\import\\b.conf", want));
        assert!(!same_final_path("\\\\?\\UNC\\server\\share\\a.conf", want));
        assert!(!same_final_path("", want));
    }
}
