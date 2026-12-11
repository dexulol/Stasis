//! Phase 2 watcher: one thread, event driven. It waits on the stop event, the WMI wake
//! event and a process-exit handle per locked PID; the wait timeout is the 1.5 s
//! re-check tick (or 500 ms while no process is locked).

use std::sync::atomic::Ordering;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, WAIT_FAILED, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{
    OpenProcess, WaitForMultipleObjects, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE,
};

use crate::config::Config;
use crate::detect;
use crate::tracker;
use crate::tray;
use crate::util::{handle_from_raw, lock, processes, OwnedHandle, PAUSED, STATUS};

const RECHECK_MS: u32 = 1500;
const POLL_MS: u32 = 500;
const VERIFY_EVERY: Duration = Duration::from_secs(300);
const MAX_LOCKED: usize = 62; // WaitForMultipleObjects limit is 64 incl. stop + wake

struct Locked {
    pid: u32,
    proc: OwnedHandle,
}

/// Opens a wait handle for the process (SYNCHRONIZE is needed to wait on it).
fn lock_process(pid: u32) -> Option<Locked> {
    match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, pid) } {
        Ok(h) => Some(Locked { pid, proc: OwnedHandle(h) }),
        Err(_) => None,
    }
}

/// Suspends every new raw input thread of `pid`. Returns how many were suspended.
fn scan_and_suspend(pid: u32, snap: &detect::Snapshot) -> usize {
    let mut n = 0;
    for hit in detect::scan(pid, snap) {
        if tracker::suspend(hit).is_ok() {
            n += 1;
        }
    }
    n
}

/// One-line summary shown in the tray tooltip and menu; refreshes the tooltip on change.
fn update_status(locked: &[Locked]) {
    let text = if PAUSED.load(Ordering::Relaxed) {
        "Paused".to_string()
    } else if locked.is_empty() {
        "Waiting for Discord".to_string()
    } else {
        let pids: Vec<String> = locked.iter().map(|l| l.pid.to_string()).collect();
        let n = tracker::count();
        format!(
            "Suspended {n} thread{} (PID {})",
            if n == 1 { "" } else { "s" },
            pids.join(", ")
        )
    };
    let changed = {
        let mut s = lock(&STATUS);
        let changed = *s != text;
        *s = text;
        changed
    };
    if changed {
        tray::refresh();
    }
}

pub fn spawn(
    cfg: Config,
    initial: Vec<(u32, String)>,
    stop: isize,
    wake: isize,
) -> Option<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("watcher".into())
        .spawn(move || run(cfg, initial, stop, wake))
        .ok()
}

fn run(cfg: Config, initial: Vec<(u32, String)>, stop: isize, wake: isize) {
    let stop = handle_from_raw(stop);
    let wake = handle_from_raw(wake);
    let mut locked: Vec<Locked> = initial
        .into_iter()
        .filter_map(|(pid, _)| lock_process(pid))
        .collect();
    let want = locked.len().max(1);
    let mut last_verify = Instant::now();
    update_status(&locked);

    loop {
        let mut handles: Vec<HANDLE> = vec![stop, wake];
        handles.extend(locked.iter().take(MAX_LOCKED).map(|l| l.proc.0));
        let timeout = if locked.is_empty() { POLL_MS } else { RECHECK_MS };

        let r = unsafe { WaitForMultipleObjects(&handles, false, timeout) };
        if r == WAIT_OBJECT_0 {
            break; // stop event
        }
        if r == WAIT_FAILED {
            std::thread::sleep(Duration::from_millis(timeout as u64));
        }

        // Drop locked processes that have exited.
        locked.retain(|l| {
            let exited = unsafe { WaitForSingleObject(l.proc.0, 0) } == WAIT_OBJECT_0;
            if exited {
                tracker::forget_pid(l.pid);
            }
            !exited
        });

        if !PAUSED.load(Ordering::Relaxed) {
            if last_verify.elapsed() >= VERIFY_EVERY {
                last_verify = Instant::now();
                tracker::verify_all();
            }
            let snap = detect::Snapshot::take();

            // Locked processes: catch any newly created raw input thread.
            for l in &locked {
                scan_and_suspend(l.pid, &snap);
            }

            // Fewer locked than at start (or none): look for a new matching process
            // (Discord restart).
            if locked.len() < want {
                for (pid, name) in processes() {
                    if !cfg.matches(&name) || locked.iter().any(|l| l.pid == pid) {
                        continue;
                    }
                    if scan_and_suspend(pid, &snap) > 0 {
                        if let Some(l) = lock_process(pid) {
                            tray::balloon(&format!("Locked onto Discord (PID {pid})"));
                            locked.push(l);
                        }
                    }
                }
            }
        }
        update_status(&locked);
    }
}
