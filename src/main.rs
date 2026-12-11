#![windows_subsystem = "windows"]

mod config;
mod console;
mod detect;
mod startup;
mod tracker;
mod tray;
mod util;
mod watcher;
mod wmi;

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use windows::core::w;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows::Win32::System::Threading::{CreateEventW, CreateMutexW};

use config::Config;
use console::Console;
use util::{processes, OwnedHandle, STOP_EVENT};

fn main() {
    let (cfg, cfg_err) = Config::load();

    // Single instance. The handle lives until the process ends.
    let _mutex = unsafe {
        match CreateMutexW(None, false, w!("Local\\Stasis_SingleInstance")) {
            Ok(h) => {
                let h = OwnedHandle(h);
                if GetLastError() == ERROR_ALREADY_EXISTS {
                    return;
                }
                h
            }
            Err(_) => return,
        }
    };

    // ---- Phase 1: console ----
    console::install_ctrl_handler();
    let con = Console::open();
    if let (Some(c), Some(e)) = (&con, &cfg_err) {
        c.red(e);
    }
    let initial = phase1(&cfg, con.as_ref());
    if let Some(c) = con {
        c.close();
    }

    // ---- Phase 2: tray + watcher ----
    let (stop, wake) = unsafe {
        let stop = CreateEventW(None, true, false, None);
        let wake = CreateEventW(None, false, false, None);
        match (stop, wake) {
            (Ok(s), Ok(w)) => (s.0 as isize, w.0 as isize),
            _ => {
                tracker::resume_all();
                return;
            }
        }
    };
    STOP_EVENT.store(stop, Ordering::Relaxed);

    wmi::spawn(cfg.target_prefix.clone(), wake);
    let watcher = watcher::spawn(cfg, initial, stop, wake);
    let _ = tray::run(watcher);
    tray::stop_watcher();
    tracker::resume_all();
}

/// Scans every 500 ms for `delay` seconds (the console stays open meanwhile), suspending and
/// printing each raw input thread as soon as it shows up. Returns the (pid, name) locked.
fn phase1(cfg: &Config, con: Option<&Console>) -> Vec<(u32, String)> {
    let say = |s: &str| {
        if let Some(c) = con {
            c.green(s);
        }
    };
    let err = |s: &str| {
        if let Some(c) = con {
            c.red(s);
        }
    };

    let deadline = Instant::now() + Duration::from_secs(cfg.delay);
    let mut locked: Vec<(u32, String)> = Vec::new();
    let mut printed = false;

    loop {
        let snap = detect::Snapshot::take();
        for (pid, name) in processes() {
            if !cfg.matches(&name) {
                continue;
            }
            for hit in detect::scan(pid, &snap) {
                let tid = hit.tid;
                let start = hit.start.clone();
                match tracker::suspend(hit) {
                    Ok(()) => {
                        if !locked.iter().any(|(p, _)| *p == pid) {
                            locked.push((pid, name.clone()));
                        }
                        let rva = match &start {
                            Some((rva, module)) => format!("0x{rva:08X} ({module})"),
                            None => "N/A".to_string(),
                        };
                        if printed {
                            say("");
                        }
                        printed = true;
                        say("RAWINPUT:");
                        say(&field("Thread Valid", "Yes"));
                        say(&field("Thread ID", &format!("0x{tid:08X}")));
                        say(&field("Start RVA", &rva));
                        say(&field("Process", &format!("{name} (PID {pid})")));
                        say(&field("State", "Suspended"));
                    }
                    Err(e) => err(&format!("Error: {name} (PID {pid}) thread 0x{tid:08X}: {e}")),
                }
            }
        }
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }

    if !printed {
        say("RAWINPUT:");
        say(&field("Thread Valid", "No"));
    }
    locked
}
fn field(label: &str, value: &str) -> String {
    format!(" {label:<14} : {value}")
}
