//! Wake-up source only: a WMI Win32_ProcessStartTrace subscription signals `wake`.
//! It usually needs admin; without it the subscription fails and the watcher's
//! 500 ms snapshot poll (the fallback) does the job. Events are never parsed.

use std::sync::atomic::Ordering;

use windows::core::{BSTR, PCWSTR};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Threading::SetEvent;
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemContext, IWbemLocator, WbemLocator, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY,
};

use crate::util::{handle_from_raw, STOPPING};

pub fn spawn(prefix: String, wake: isize) {
    let _ = std::thread::Builder::new().name("wmi".into()).spawn(move || {
        // Failure (typically no admin) is fine: the watcher's snapshot poll covers it.
        let _ = run(&prefix, wake);
    });
}

fn run(prefix: &str, wake: isize) -> Result<(), String> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED)
            .ok()
            .map_err(|e| e.to_string())?;
        let r = subscribe(prefix, handle_from_raw(wake));
        CoUninitialize();
        r
    }
}

unsafe fn subscribe(prefix: &str, wake: HANDLE) -> Result<(), String> {
    let es = |e: windows::core::Error| e.to_string();

    let locator: IWbemLocator =
        CoCreateInstance(&WbemLocator, None::<&windows::core::IUnknown>, CLSCTX_INPROC_SERVER)
            .map_err(es)?;
    let svc = locator
        .ConnectServer(
            &BSTR::from("ROOT\\CIMV2"),
            &BSTR::new(),
            &BSTR::new(),
            &BSTR::new(),
            0,
            &BSTR::new(),
            None::<&IWbemContext>,
        )
        .map_err(es)?;
    CoSetProxyBlanket(
        &svc,
        10, // RPC_C_AUTHN_WINNT
        0,  // RPC_C_AUTHZ_NONE
        PCWSTR::null(),
        RPC_C_AUTHN_LEVEL_CALL,
        RPC_C_IMP_LEVEL_IMPERSONATE,
        None,
        EOAC_NONE,
    )
    .map_err(es)?;

    let query = if prefix.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        format!("SELECT * FROM Win32_ProcessStartTrace WHERE ProcessName LIKE '{prefix}%'")
    } else {
        "SELECT * FROM Win32_ProcessStartTrace".to_string()
    };
    let events = svc
        .ExecNotificationQuery(
            &BSTR::from("WQL"),
            &BSTR::from(query.as_str()),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None::<&IWbemContext>,
        )
        .map_err(es)?;

    let mut objs: [Option<IWbemClassObject>; 1] = [None];
    while !STOPPING.load(Ordering::Relaxed) {
        let mut returned = 0u32;
        let hr = events.Next(1000, &mut objs, &mut returned);
        if hr.is_err() {
            return Err(format!("event wait failed: {hr:?}"));
        }
        if returned > 0 {
            objs[0] = None;
            let _ = SetEvent(wake);
        }
    }
    Ok(())
}
