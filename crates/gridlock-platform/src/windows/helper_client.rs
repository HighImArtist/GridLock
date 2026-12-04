//! Running the privileged helper through UAC.
//!
//! The helper must be installed in `Program Files\GridLock` (admin-only
//! writable; path from the shell's known folder, not `%ProgramFiles%`).
//! UAC can't pass stdin or stdout, so (rules in `crate::winhandoff`):
//! * the request is the command line (identifiers only), shown in the UAC
//!   prompt's details, plus `--nonce <hex>`;
//! * the answer is `C:\ProgramData\GridLock\helper\answer-<nonce>.json`, in
//!   the locked-down data folder (admins write, users read), and only taken
//!   when it carries this request's nonce;
//! * a VPN config to import is `%LOCALAPPDATA%\GridLock\import\<sha256>.conf`,
//!   held open by the UI (no write or delete sharing) until the helper exits;
//!   the helper reads it once by handle, checks it is that exact plain file
//!   and that its digest matches the request, and never deletes it. The UI
//!   removes it on every path.

use super::{data_dir, ensure_data_dirs, is_reparse_point, known_folder, wide};
use crate::winhandoff::{ANSWER_MAX_AGE, answer_file_name, import_file_name, is_answer_file, same_final_path};
use ::windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, HANDLE};
use ::windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_NAME_NORMALIZED,
    GETFINALPATHNAMEBYHANDLE_FLAGS, GetFileInformationByHandle, GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
};
use ::windows::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
use ::windows::Win32::UI::Shell::{
    FOLDERID_LocalAppData, FOLDERID_ProgramFiles, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    ShellExecuteExW,
};
use ::windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use ::windows::core::PCWSTR;
use gridlock_core::protocol::{Request, Response, command_line, decode_answer, encode_answer, new_nonce};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;

const MAX_IMPORT: u64 = 64 * 1024;
const FILE_SHARE_READ: u32 = 0x1;
const FILE_SHARE_WRITE: u32 = 0x2;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

pub fn helper_path() -> Option<PathBuf> {
    known_folder(&FOLDERID_ProgramFiles).map(|p| p.join("GridLock").join("gridlock-helper.exe"))
}

fn answers_dir() -> PathBuf {
    data_dir().join("helper")
}

fn import_dir() -> Option<PathBuf> {
    known_folder(&FOLDERID_LocalAppData).map(|p| p.join("GridLock").join("import"))
}

pub fn installed() -> Result<(), String> {
    match helper_path() {
        Some(p) if p.is_file() => Ok(()),
        Some(p) => Err(format!("privileged helper not installed ({})", p.display())),
        None => Err("can't locate Program Files".into()),
    }
}

/// Helper side: write the answer for `nonce` into a new file of its own in
/// the locked-down folder (never through an existing file or link), after
/// removing this folder's old answers.
pub fn write_answer(nonce: &str, resp: &Response) {
    if ensure_data_dirs().is_err() {
        return; // a folder GridLock can't trust gets nothing
    }
    let dir = answers_dir();
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let old = e.file_name().to_str().is_some_and(is_answer_file)
                && std::fs::symlink_metadata(e.path())
                    .is_ok_and(|m| m.is_file() && m.modified().is_ok_and(|t| t.elapsed().is_ok_and(|a| a > ANSWER_MAX_AGE)))
                && !is_reparse_point(&e.path());
            if old {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    if let Ok(mut f) = OpenOptions::new().write(true).create_new(true).open(dir.join(answer_file_name(nonce))) {
        let _ = f.write_all(encode_answer(nonce, resp).as_bytes());
    }
}

/// Helper side: read the VPN config the UI handed over for `sha256`, once,
/// by handle. Refused unless the handle is a plain file with one link at
/// exactly `%LOCALAPPDATA%\GridLock\import\<sha256>.conf` (no reparse point
/// anywhere on the way) and the text has that digest. Never deleted here.
pub fn take_import(sha256: &str) -> Result<String, String> {
    let name = import_file_name(sha256).ok_or("bad digest")?;
    let path = import_dir().ok_or("can't locate this user's AppData")?.join(name);
    let f = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&path)
        .map_err(|e| {
            format!("no config to import ({e}). The import only works when the administrator account is the one signed in to Windows.")
        })?;
    check_handle(&f, &path.to_string_lossy())?;
    let mut s = String::new();
    (&f).take(MAX_IMPORT + 1).read_to_string(&mut s).map_err(|e| format!("couldn't read the config: {e}"))?;
    if s.len() as u64 > MAX_IMPORT {
        return Err("input larger than 64 KiB".into());
    }
    crate::approved_text(s, sha256)
}

fn check_handle(f: &File, expected: &str) -> Result<(), String> {
    let h = HANDLE(f.as_raw_handle());
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: `h` is an open file handle owned by `f`; `info` is a valid out-structure.
    unsafe { GetFileInformationByHandle(h, &mut info) }.map_err(|e| format!("can't inspect the config file: {e}"))?;
    if info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_DIRECTORY.0) != 0 {
        return Err("the config handoff is a link or a folder; refusing it".into());
    }
    if info.nNumberOfLinks != 1 {
        return Err("the config handoff has more than one name (hard link); refusing it".into());
    }
    let mut buf = vec![0u16; 1024];
    // SAFETY: as above; the buffer outlives the call and its length is passed.
    let n = unsafe { GetFinalPathNameByHandleW(h, &mut buf, GETFINALPATHNAMEBYHANDLE_FLAGS(FILE_NAME_NORMALIZED.0 | VOLUME_NAME_DOS.0)) }
        as usize;
    if n == 0 || n >= buf.len() {
        return Err("can't tell where the config handoff really is; refusing it".into());
    }
    let real = String::from_utf16_lossy(&buf[..n]);
    if !same_final_path(&real, expected) {
        return Err("the config handoff resolves to another file (redirected); refusing it".into());
    }
    Ok(())
}

/// UI side: the handoff file, held open (no write/delete sharing) until
/// dropped, then removed.
struct ImportHandoff {
    path: PathBuf,
    file: Option<File>,
}

impl ImportHandoff {
    fn create(text: &str) -> Result<Self, String> {
        let dir = import_dir().ok_or("can't locate this user's AppData")?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("couldn't prepare the config handoff: {e}"))?;
        if is_reparse_point(&dir) || dir.parent().is_some_and(is_reparse_point) {
            return Err("the GridLock import folder is a link; refusing to write a private key there".into());
        }
        // Earlier versions used one fixed name; never leave a key behind.
        let _ = std::fs::remove_file(dir.join("pending.conf"));
        let sha = crate::config_digest(text);
        let path = dir.join(import_file_name(&sha).ok_or("bad digest")?);
        let _ = std::fs::remove_file(&path);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)
            .map_err(|e| format!("couldn't hand the config to the helper: {e}"))?;
        if let Err(e) = file.write_all(text.as_bytes()).and_then(|_| file.sync_all()) {
            drop(file);
            let _ = std::fs::remove_file(&path);
            return Err(format!("couldn't hand the config to the helper: {e}"));
        }
        Ok(ImportHandoff { path, file: Some(file) })
    }
}

impl Drop for ImportHandoff {
    fn drop(&mut self) {
        drop(self.file.take());
        let _ = std::fs::remove_file(&self.path);
    }
}

pub fn run(req: &Request, stdin: Option<&str>) -> Response {
    let exe = match helper_path() {
        Some(p) if p.is_file() => p,
        _ => return Response::err(format!("Admin changes are unavailable: {}", installed().err().unwrap_or_default())),
    };
    let nonce = new_nonce();
    let mut args = req.to_args();
    args.extend(["--nonce".to_string(), nonce.clone()]);
    let args = match command_line(&args) {
        Ok(a) => a,
        Err(e) => return Response::err(e),
    };
    // Removed again when this function returns, whatever happens.
    let _handoff = match stdin.map(ImportHandoff::create).transpose() {
        Ok(h) => h,
        Err(e) => return Response::err(e),
    };
    let (wexe, wargs, verb) = (wide(&exe), wide(&args), wide("runas"));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(wexe.as_ptr()),
        lpParameters: PCWSTR(wargs.as_ptr()),
        // The helper is a GUI-subsystem program without a window of its
        // own; showing normally lets its confirmation dialog appear.
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: every string outlives the call; hProcess is closed below.
    if let Err(e) = unsafe { ShellExecuteExW(&mut info) } {
        return if e.code() == ERROR_CANCELLED.to_hresult() {
            Response::err("Not authorized — nothing was changed.")
        } else {
            Response::err(format!("couldn't start the helper: {e}"))
        };
    }
    let mut code = 1u32;
    // SAFETY: hProcess is valid because of SEE_MASK_NOCLOSEPROCESS.
    unsafe {
        WaitForSingleObject(info.hProcess, INFINITE);
        let _ = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
    }
    match std::fs::read(answers_dir().join(answer_file_name(&nonce))) {
        Ok(b) => {
            decode_answer(&b, &nonce).unwrap_or_else(|| Response::err(format!("the helper's answer couldn't be read (exit code {code})")))
        }
        Err(_) => Response::err(format!("the helper gave no answer (exit code {code})")),
    }
}
