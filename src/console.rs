use windows::core::w;
use windows::Win32::Foundation::{BOOL, HANDLE};
use windows::Win32::System::Console::{
    AllocConsole, FreeConsole, GetConsoleMode, GetStdHandle, SetConsoleCtrlHandler, SetConsoleMode,
    SetConsoleTitleW, WriteConsoleW, CONSOLE_MODE, CTRL_BREAK_EVENT, CTRL_CLOSE_EVENT,
    CTRL_C_EVENT, CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
    STD_OUTPUT_HANDLE,
};

pub const GREEN: &str = "\x1b[32m";
pub const RED: &str = "\x1b[31m";

pub struct Console {
    out: HANDLE,
}

impl Console {
    /// Opens a console with black background and green text (ANSI / VT).
    pub fn open() -> Option<Console> {
        unsafe {
            AllocConsole().ok()?;
            let _ = SetConsoleTitleW(w!("Stasis"));
            let out = GetStdHandle(STD_OUTPUT_HANDLE).ok()?;
            let mut mode = CONSOLE_MODE(0);
            GetConsoleMode(out, &mut mode).ok()?;
            SetConsoleMode(out, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING).ok()?;
            let c = Console { out };
            c.write("\x1b[40m\x1b[32m\x1b[2J\x1b[H");
            Some(c)
        }
    }

    pub fn write(&self, s: &str) {
        let buf: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let _ = WriteConsoleW(self.out, &buf, None, None);
        }
    }

    pub fn green(&self, s: &str) {
        self.write(&format!("{GREEN}{s}\r\n"));
    }

    pub fn red(&self, s: &str) {
        self.write(&format!("{RED}{s}{GREEN}\r\n"));
    }

    pub fn close(self) {
        unsafe {
            let _ = FreeConsole();
        }
    }
}

unsafe extern "system" fn ctrl_handler(ctrl: u32) -> BOOL {
    if matches!(
        ctrl,
        CTRL_C_EVENT | CTRL_BREAK_EVENT | CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT
    ) {
        // Closing the console kills the process: never leave a thread frozen.
        crate::tracker::resume_all();
    }
    BOOL(0)
}

pub fn install_ctrl_handler() {
    unsafe {
        let _ = SetConsoleCtrlHandler(Some(ctrl_handler), true);
    }
}
