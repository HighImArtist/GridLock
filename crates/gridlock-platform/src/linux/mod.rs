//! Linux backend.
pub mod actions;
pub mod allow;
pub mod cpu;
pub mod firewall;
pub mod helper_client;
pub mod io;
pub mod kde;
pub mod packages;
pub mod security;
pub mod tweaks;
pub mod vpn;

/// The whole environment of the helper and of every tool it runs: a fixed
/// PATH of root-owned folders and the C locale. Nothing from the caller.
pub const HELPER_ENV: &[(&str, &str)] = &[("PATH", "/usr/sbin:/usr/bin:/sbin:/bin"), ("LC_ALL", "C")];

static CALLER_UID: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();

/// The account that started the helper through pkexec. `None` in the UI
/// process and when the helper was started some other way.
pub fn caller_uid() -> Option<u32> {
    CALLER_UID.get().copied().flatten()
}

/// Replace this process's environment with [`HELPER_ENV`]. pkexec already
/// passes only a few variables; this also covers a helper started some
/// other way (sudo with preserved variables). First thing in the helper's
/// `main`.
///
/// # Safety
/// No other thread may exist yet (it changes the process environment).
pub unsafe fn sanitize_process_env() {
    // pkexec drops the caller's environment and then sets PKEXEC_UID itself,
    // so the caller cannot choose this value.
    let _ = CALLER_UID.set(std::env::var("PKEXEC_UID").ok().and_then(|v| v.parse().ok()));
    let keys: Vec<std::ffi::OsString> = std::env::vars_os().map(|(k, _)| k).collect();
    // SAFETY: the caller guarantees no other thread exists yet.
    unsafe {
        for k in keys {
            if !k.is_empty() && !k.to_string_lossy().contains(['=', '\0']) {
                std::env::remove_var(k);
            }
        }
        for (k, v) in HELPER_ENV {
            std::env::set_var(k, v);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn helper_env_is_fixed_and_root_owned() {
        let keys: Vec<&str> = super::HELPER_ENV.iter().map(|(k, _)| *k).collect();
        assert_eq!(keys, ["PATH", "LC_ALL"]);
        let path = super::HELPER_ENV[0].1;
        assert!(path.split(':').all(|d| ["/usr/sbin", "/usr/bin", "/sbin", "/bin"].contains(&d)), "{path}");
    }
}
