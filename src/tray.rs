use std::mem::{size_of, zeroed};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::thread::JoinHandle;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::SetEvent;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, LoadIconW, PostMessageW, PostQuitMessage,
    RegisterClassW, SetForegroundWindow, TrackPopupMenu, TranslateMessage, HMENU, IDI_APPLICATION,
    MF_CHECKED, MF_STRING, MSG, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP,
    WM_DESTROY, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSW, WINDOW_EX_STYLE, WINDOW_STYLE,
};

use crate::util::{
    handle_from_raw, lock, set_status, wide, MAIN_HWND, PAUSED, STATUS, STOPPING,
    STOP_EVENT,
};
use crate::{startup, tracker};

const WM_TRAY: u32 = WM_APP + 1;
const WM_BALLOON: u32 = WM_APP + 2;
const WM_REFRESH: u32 = WM_APP + 3;
const ID_STATUS: usize = 1;
const ID_PAUSE: usize = 2;
const ID_STARTUP: usize = 3;
const ID_EXIT: usize = 4;

#[link(name = "user32")]
extern "system" {
    fn RegisterWindowMessageW(name: *const u16) -> u32;
}

static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
static BALLOON: Mutex<Option<String>> = Mutex::new(None);
static WATCHER: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);

/// Queues a tray balloon; callable from any thread.
pub fn balloon(text: &str) {
    *lock(&BALLOON) = Some(text.to_string());
    let raw = MAIN_HWND.load(Ordering::Relaxed);
    if raw != 0 {
        unsafe {
            let _ = PostMessageW(HWND(raw as _), WM_BALLOON, WPARAM(0), LPARAM(0));
        }
    }
}

/// Asks the tray thread to refresh the tooltip from the current status; any thread.
pub fn refresh() {
    let raw = MAIN_HWND.load(Ordering::Relaxed);
    if raw != 0 {
        unsafe {
            let _ = PostMessageW(HWND(raw as _), WM_REFRESH, WPARAM(0), LPARAM(0));
        }
    }
}

fn update_tooltip(hwnd: HWND) {
    let mut nid = base_data(hwnd);
    nid.uFlags = NIF_TIP;
    copy_wide(&mut nid.szTip, &format!("Stasis: {}", lock(&STATUS)));
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

fn copy_wide(dst: &mut [u16], s: &str) {
    let mut i = 0;
    for c in s.encode_utf16() {
        if i + 1 >= dst.len() {
            break;
        }
        dst[i] = c;
        i += 1;
    }
    dst[i] = 0;
}

fn base_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut nid: NOTIFYICONDATAW = unsafe { zeroed() };
    nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    nid
}

fn add_icon(hwnd: HWND) -> bool {
    let mut nid = base_data(hwnd);
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap_or_default();
    copy_wide(&mut nid.szTip, "Stasis");
    unsafe { Shell_NotifyIconW(NIM_ADD, &nid) }.as_bool()
}

fn show_balloon(hwnd: HWND) {
    let Some(text) = lock(&BALLOON).take() else { return };
    let mut nid = base_data(hwnd);
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_INFO;
    copy_wide(&mut nid.szInfoTitle, "Stasis");
    copy_wide(&mut nid.szInfo, &text);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

fn show_menu(hwnd: HWND) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let status = format!("Status: {}", lock(&STATUS));
        let pause = if PAUSED.load(Ordering::Relaxed) { "Resume watching" } else { "Pause watching" };
        let startup_flags = if startup::is_enabled() { MF_STRING | MF_CHECKED } else { MF_STRING };

        for (flags, id, text) in [
            (MF_STRING, ID_STATUS, status.as_str()),
            (MF_STRING, ID_PAUSE, pause),
            (startup_flags, ID_STARTUP, "Run at startup"),
            (MF_STRING, ID_EXIT, "Exit"),
        ] {
            let t = wide(text);
            let _ = AppendMenuW(menu, flags, id, PCWSTR(t.as_ptr()));
        }

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd,
            None,
        );
        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);

        match cmd.0 as usize {
            ID_STATUS => {
                *lock(&BALLOON) = Some(lock(&STATUS).clone());
                show_balloon(hwnd);
            }
            ID_PAUSE => {
                let now = !PAUSED.load(Ordering::Relaxed);
                PAUSED.store(now, Ordering::Relaxed);
                set_status(if now { "Paused" } else { "Resumed" });
                update_tooltip(hwnd);
            }
            ID_STARTUP => {
                let _ = startup::set_enabled(!startup::is_enabled());
            }
            ID_EXIT => shutdown(hwnd),
            _ => {}
        }
    }
}

/// Stops the watcher and waits for it, so nothing can re-suspend after resume_all.
pub fn stop_watcher() {
    STOPPING.store(true, Ordering::Relaxed);
    unsafe {
        let _ = SetEvent(handle_from_raw(STOP_EVENT.load(Ordering::Relaxed)));
    }
    let h = lock(&WATCHER).take();
    if let Some(h) = h {
        let _ = h.join();
    }
}

fn shutdown(hwnd: HWND) {
    stop_watcher();
    tracker::resume_all();
    let nid = base_data(hwnd);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        let _ = DestroyWindow(hwnd);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // Explorer restarted (or the taskbar appeared late): the icon is gone, add it again.
    let tc = TASKBAR_CREATED.load(Ordering::Relaxed);
    if tc != 0 && msg == tc {
        if add_icon(hwnd) {
            update_tooltip(hwnd);
        }
        return LRESULT(0);
    }
    match msg {
        WM_TRAY => {
            let ev = (lp.0 as u32) & 0xFFFF;
            if ev == WM_RBUTTONUP || ev == WM_LBUTTONUP {
                show_menu(hwnd);
            }
            LRESULT(0)
        }
        WM_BALLOON => {
            show_balloon(hwnd);
            LRESULT(0)
        }
        WM_REFRESH => {
            update_tooltip(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Runs the tray on the calling (main) thread until Exit.
pub fn run(watcher: Option<JoinHandle<()>>) -> Result<(), String> {
    *lock(&WATCHER) = watcher;
    unsafe {
        let name = wide("TaskbarCreated");
        TASKBAR_CREATED.store(RegisterWindowMessageW(name.as_ptr()), Ordering::Relaxed);
        let hinst = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let class = w!("StasisTrayWindow");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: class,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return Err("RegisterClassW failed".to_string());
        }
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class,
            w!("Stasis"),
            WINDOW_STYLE::default(),
            0,
            0,
            0,
            0,
            HWND::default(),
            HMENU::default(),
            hinst,
            None,
        )
        .map_err(|e| e.to_string())?;
        MAIN_HWND.store(hwnd.0 as isize, Ordering::Relaxed);

        // If the taskbar is not ready yet (login) this fails; the TaskbarCreated message
        // re-adds the icon later, so keep running either way.
        if add_icon(hwnd) {
            // The watcher may have set its first status before this window existed.
            update_tooltip(hwnd);
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}
