//! "Run at startup" toggle: HKCU\Software\Microsoft\Windows\CurrentVersion\Run

use windows::core::PCWSTR;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ,
};

use crate::util::wide;

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const VALUE_NAME: &str = "Stasis";

fn open_key() -> Option<HKEY> {
    let key = wide(RUN_KEY);
    let mut hk = HKEY::default();
    let rc = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            0,
            KEY_QUERY_VALUE | KEY_SET_VALUE,
            &mut hk,
        )
    };
    if rc == ERROR_SUCCESS {
        Some(hk)
    } else {
        None
    }
}

pub fn is_enabled() -> bool {
    let Some(hk) = open_key() else { return false };
    let name = wide(VALUE_NAME);
    let rc = unsafe { RegQueryValueExW(hk, PCWSTR(name.as_ptr()), None, None, None, None) };
    unsafe {
        let _ = RegCloseKey(hk);
    }
    rc == ERROR_SUCCESS
}

pub fn set_enabled(enable: bool) -> Result<(), String> {
    let hk = open_key().ok_or_else(|| "cannot open Run key".to_string())?;
    let name = wide(VALUE_NAME);
    let rc = if enable {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let quoted = format!("\"{}\"", exe.display());
        let data: Vec<u8> = wide(&quoted).iter().flat_map(|c| c.to_le_bytes()).collect();
        unsafe { RegSetValueExW(hk, PCWSTR(name.as_ptr()), 0, REG_SZ, Some(&data)) }
    } else {
        unsafe { RegDeleteValueW(hk, PCWSTR(name.as_ptr())) }
    };
    unsafe {
        let _ = RegCloseKey(hk);
    }
    if rc == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("registry error {}", rc.0))
    }
}
