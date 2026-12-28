//! The VirusTotal key lives in the OS credential store: Windows Credential
//! Manager (generic credential "GridLock/VirusTotal", as in the legacy app) or
//! the desktop keyring over the freedesktop Secret Service API (KWallet,
//! GNOME Keyring, KeePassXC). Never in a file, never in the binary, never
//! logged, never shown back in the UI.

pub const TARGET: &str = "GridLock/VirusTotal";

/// Where the key is kept, for the UI text.
#[cfg(windows)]
pub const STORE_NAME: &str = "Windows Credential Manager";
#[cfg(not(windows))]
pub const STORE_NAME: &str = "the desktop keyring (Secret Service)";

#[cfg(not(windows))]
pub use ss::{delete, read, write};
#[cfg(windows)]
pub use win::{delete, read, write};

#[cfg(windows)]
mod win {
    use super::TARGET;
    use windows::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW,
    };
    use windows::core::{PCWSTR, PWSTR};

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn read() -> Result<Option<String>, String> {
        let target = wide(TARGET);
        let mut pcred: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: `target` is NUL-terminated and outlives the call; on success
        // `pcred` points at a CREDENTIALW the system allocated, read once and
        // released with CredFree.
        unsafe {
            if CredReadW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None, &mut pcred).is_err() {
                return Ok(None);
            }
            let cred = &*pcred;
            let bytes = std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize).to_vec();
            CredFree(pcred as *const core::ffi::c_void);
            Ok(String::from_utf8(bytes).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()))
        }
    }

    pub fn write(secret: &str) -> Result<(), String> {
        let mut target = wide(TARGET);
        let mut blob = secret.as_bytes().to_vec();
        let cred = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(target.as_mut_ptr()),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        // SAFETY: every pointer in `cred` refers to a live local buffer.
        unsafe { CredWriteW(&cred, 0) }.map_err(|_| "Could not save the key to Credential Manager".to_string())
    }

    pub fn delete() -> Result<(), String> {
        let target = wide(TARGET);
        // SAFETY: NUL-terminated target that outlives the call.
        unsafe { CredDeleteW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None) }.map_err(|_| "No key was stored".to_string())
    }
}

#[cfg(not(windows))]
mod ss {
    //! Minimal Secret Service client (org.freedesktop.Secret.*) on zbus's
    //! blocking API. "plain" session: the secret crosses only the user's own
    //! session bus. Reads never unlock or prompt; saving may show the
    //! keyring's own unlock dialog, because the user asked for it.
    use std::collections::HashMap;
    use std::time::Duration;
    use zbus::blocking::{Connection, Proxy};
    use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

    const DEST: &str = "org.freedesktop.secrets";
    const PATH: &str = "/org/freedesktop/secrets";
    const SERVICE: &str = "org.freedesktop.Secret.Service";
    const ITEM: &str = "org.freedesktop.Secret.Item";
    const COLLECTION: &str = "org.freedesktop.Secret.Collection";
    const PROMPT: &str = "org.freedesktop.Secret.Prompt";

    fn attrs() -> HashMap<&'static str, &'static str> {
        HashMap::from([("application", "gridlock"), ("service", "virustotal")])
    }

    struct Session {
        conn: Connection,
        path: OwnedObjectPath,
    }

    fn e(err: zbus::Error) -> String {
        err.to_string()
    }

    impl Session {
        fn open() -> Result<Session, String> {
            let conn = Connection::session().map_err(|x| format!("no D-Bus session bus: {x}"))?;
            let (_, path): (OwnedValue, OwnedObjectPath) = Proxy::new(&conn, DEST, PATH, SERVICE)
                .and_then(|svc| svc.call("OpenSession", &("plain", Value::from(""))))
                .map_err(|x| format!("no desktop keyring (Secret Service) is running: {x}"))?;
            Ok(Session { conn, path })
        }

        fn proxy<'a>(&'a self, path: &'a str, iface: &'a str) -> Result<Proxy<'a>, String> {
            Proxy::new(&self.conn, DEST, path, iface).map_err(e)
        }

        fn search(&self) -> Result<(Vec<OwnedObjectPath>, Vec<OwnedObjectPath>), String> {
            self.proxy(PATH, SERVICE)?.call("SearchItems", &(attrs(),)).map_err(e)
        }

        /// Show the keyring's own prompt and wait (at most two minutes).
        fn prompt(&self, path: &OwnedObjectPath) -> Result<(), String> {
            if path.as_str() == "/" {
                return Ok(());
            }
            let p = self.proxy(path.as_str(), PROMPT)?;
            let mut signals = p.receive_signal("Completed").map_err(e)?;
            p.call_method("Prompt", &("",)).map_err(e)?;
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let r = signals.next().map(|m| m.body().deserialize::<(bool, OwnedValue)>().map(|(dismissed, _)| dismissed));
                let _ = tx.send(r);
            });
            match rx.recv_timeout(Duration::from_secs(120)) {
                Ok(Some(Ok(false))) => Ok(()),
                Ok(Some(Ok(true))) => Err("cancelled at the keyring prompt".into()),
                _ => Err("the keyring prompt didn't complete".into()),
            }
        }

        fn close(self) {
            if let Ok(p) = self.proxy(self.path.as_str(), "org.freedesktop.Secret.Session") {
                let _ = p.call_method("Close", &());
            }
        }
    }

    /// Run `f` on an open session and always close it afterwards.
    fn with<T>(f: impl FnOnce(&Session) -> Result<T, String>) -> Result<T, String> {
        let s = Session::open()?;
        let r = f(&s);
        s.close();
        r
    }

    /// The stored key, if the keyring is unlocked. Never prompts.
    pub fn read() -> Result<Option<String>, String> {
        with(|s| {
            let (unlocked, locked) = s.search()?;
            match unlocked.first() {
                Some(item) => {
                    let (_, _, value, _): (OwnedObjectPath, Vec<u8>, Vec<u8>, String) =
                        s.proxy(item.as_str(), ITEM)?.call("GetSecret", &(ObjectPath::from(&s.path),)).map_err(e)?;
                    Ok(String::from_utf8(value).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty()))
                }
                None if !locked.is_empty() => Err("the key is stored but the keyring is locked".into()),
                None => Ok(None),
            }
        })
    }

    pub fn write(secret: &str) -> Result<(), String> {
        with(|s| {
            let svc = s.proxy(PATH, SERVICE)?;
            let col: OwnedObjectPath = svc.call("ReadAlias", &("default",)).map_err(e)?;
            if col.as_str() == "/" {
                return Err("no default keyring exists yet; create one in the keyring manager first".into());
            }
            let collection = s.proxy(col.as_str(), COLLECTION)?;
            if collection.get_property::<bool>("Locked").unwrap_or(false) {
                let (_, prompt): (Vec<OwnedObjectPath>, OwnedObjectPath) =
                    svc.call("Unlock", &(vec![ObjectPath::from(&col)],)).map_err(e)?;
                s.prompt(&prompt)?;
            }
            let props: HashMap<&str, Value> = HashMap::from([
                ("org.freedesktop.Secret.Item.Label", Value::from("GridLock VirusTotal API key")),
                ("org.freedesktop.Secret.Item.Attributes", Value::from(attrs())),
            ]);
            let secret = (ObjectPath::from(&s.path), Vec::<u8>::new(), secret.as_bytes().to_vec(), "text/plain");
            let (_, prompt): (OwnedObjectPath, OwnedObjectPath) = collection.call("CreateItem", &(props, secret, true)).map_err(e)?;
            s.prompt(&prompt)
        })
    }

    pub fn delete() -> Result<(), String> {
        with(|s| {
            let (unlocked, locked) = s.search()?;
            if unlocked.is_empty() && locked.is_empty() {
                return Err("No key was stored".into());
            }
            for item in unlocked.iter().chain(&locked) {
                let prompt: OwnedObjectPath = s.proxy(item.as_str(), ITEM)?.call("Delete", &()).map_err(e)?;
                s.prompt(&prompt)?;
            }
            Ok(())
        })
    }
}
