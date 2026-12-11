//! Registry of threads this tool has suspended. Handles stay open while tracked, so a
//! thread id cannot be recycled by the OS and we never touch a stranger's thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use windows::Win32::Foundation::{CloseHandle, GetLastError};
use windows::Win32::System::Threading::{ResumeThread, SuspendThread};

use crate::detect::Hit;
use crate::util::{handle_from_raw, lock};

struct Tracked {
    pid: u32,
    tid: u32,
    handle: isize,
    /// How many suspends we issued (resumed the same number of times on exit).
    ours: u32,
}

static TRACKED: Mutex<Vec<Tracked>> = Mutex::new(Vec::new());
/// Set by resume_all (while holding the lock): after it, nothing may be suspended again.
static CLOSED: AtomicBool = AtomicBool::new(false);

pub fn is_tracked(pid: u32, tid: u32) -> bool {
    lock(&TRACKED).iter().any(|t| t.pid == pid && t.tid == tid)
}

pub fn count() -> usize {
    lock(&TRACKED).len()
}

/// Suspends the hit's thread and starts tracking it. Never double-suspends.
pub fn suspend(hit: Hit) -> Result<(), String> {
    let mut list = lock(&TRACKED);
    if CLOSED.load(Ordering::SeqCst) {
        return Err("shutting down".to_string());
    }
    if list.iter().any(|t| t.pid == hit.pid && t.tid == hit.tid) {
        return Err("already suspended by this tool".to_string());
    }
    let prev = unsafe { SuspendThread(hit.handle.0) };
    if prev == u32::MAX {
        let code = unsafe { GetLastError() };
        return Err(format!("SuspendThread failed (error {})", code.0));
    }
    list.push(Tracked {
        pid: hit.pid,
        tid: hit.tid,
        handle: hit.handle.into_raw(),
        ours: 1,
    });
    Ok(())
}

/// The process exited: close our handles without touching the (dead) threads.
pub fn forget_pid(pid: u32) {
    let mut list = lock(&TRACKED);
    list.retain(|t| {
        if t.pid == pid {
            unsafe {
                let _ = CloseHandle(handle_from_raw(t.handle));
            }
            false
        } else {
            true
        }
    });
}

/// Verifies every tracked thread is still suspended. A thread's suspend count can only be
/// read via SuspendThread's return value: a previous count of 0 means something resumed it,
/// so our extra suspend is kept (it is suspended again); otherwise the probe is undone with
/// ResumeThread (the count never reaches 0, so the thread never runs). A failing handle means
/// the thread is gone, and the entry is dropped so the watcher can find its replacement.
/// Returns (re-suspended, dropped).
pub fn verify_all() -> (u32, u32) {
    let (mut resuspended, mut dropped) = (0, 0);
    let mut list = lock(&TRACKED);
    list.retain_mut(|t| {
        let h = handle_from_raw(t.handle);
        let prev = unsafe { SuspendThread(h) };
        if prev == u32::MAX {
            unsafe {
                let _ = CloseHandle(h);
            }
            dropped += 1;
            return false;
        }
        if prev == 0 {
            resuspended += 1; // it had been resumed; now suspended again
        } else {
            unsafe {
                ResumeThread(h);
            }
        }
        true
    });
    (resuspended, dropped)
}

/// Resumes every thread this tool suspended (Exit, console close, Ctrl+C).
pub fn resume_all() {
    let mut list = lock(&TRACKED);
    CLOSED.store(true, Ordering::SeqCst);
    for t in list.drain(..) {
        let h = handle_from_raw(t.handle);
        for _ in 0..t.ours {
            unsafe {
                ResumeThread(h);
            }
        }
        unsafe {
            let _ = CloseHandle(h);
        }
    }
}
