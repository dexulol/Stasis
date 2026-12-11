use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize};
use std::sync::{Mutex, MutexGuard};

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};

// ---------- shared runtime state ----------
pub static PAUSED: AtomicBool = AtomicBool::new(false);
pub static STOPPING: AtomicBool = AtomicBool::new(false);
pub static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);
pub static STOP_EVENT: AtomicIsize = AtomicIsize::new(0);
pub static STATUS: Mutex<String> = Mutex::new(String::new());

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn set_status(s: &str) {
    *lock(&STATUS) = s.to_string();
}

// ---------- handles ----------
pub struct OwnedHandle(pub HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

impl OwnedHandle {
    /// Gives up ownership and returns the raw value.
    pub fn into_raw(self) -> isize {
        let raw = self.0 .0 as isize;
        std::mem::forget(self);
        raw
    }
}

pub fn handle_from_raw(raw: isize) -> HANDLE {
    HANDLE(raw as _)
}

// ---------- strings ----------
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

pub fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
}

// ---------- processes ----------
/// Snapshot of (pid, exe name) for every running process.
pub fn processes() -> Vec<(u32, String)> {
    let mut out = Vec::new();
    let snap = match unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
        Ok(h) => OwnedHandle(h),
        Err(_) => return out,
    };
    let mut e = PROCESSENTRY32W::default();
    e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    unsafe {
        if Process32FirstW(snap.0, &mut e).is_ok() {
            loop {
                out.push((e.th32ProcessID, from_wide(&e.szExeFile)));
                if Process32NextW(snap.0, &mut e).is_err() {
                    break;
                }
            }
        }
    }
    out
}
