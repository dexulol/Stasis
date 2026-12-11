//! Raw input thread detection (shared by Phase 1 and the watcher).
//!  a) GetThreadDescription contains "rawinput"
//!  b) thread start address lies inside discord_utils.node
//!  c) thread owns a window of class "raw_input"

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::ffi::c_void;

use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, Thread32First, Thread32Next,
    MODULEENTRY32W, TH32CS_SNAPMODULE, TH32CS_SNAPMODULE32, TH32CS_SNAPTHREAD, THREADENTRY32,
};
use windows::Win32::System::Threading::{
    OpenThread, THREAD_QUERY_INFORMATION, THREAD_QUERY_LIMITED_INFORMATION, THREAD_SUSPEND_RESUME,
};

use crate::tracker;
use crate::util::{from_wide, lock, OwnedHandle};

// Declared by hand: stable ABI, and avoids depending on crate feature layout.
#[link(name = "user32")]
extern "system" {
    fn FindWindowExW(parent: isize, after: isize, class: *const u16, title: *const u16) -> isize;
    fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetThreadDescription(thread: *mut c_void, desc: *mut *mut u16) -> i32;
    fn LocalFree(mem: *mut c_void) -> *mut c_void;
}

#[link(name = "ntdll")]
extern "system" {
    fn NtQueryInformationThread(
        thread: *mut c_void,
        class: i32,
        info: *mut c_void,
        len: u32,
        ret_len: *mut u32,
    ) -> i32;
}

const THREAD_QUERY_SET_WIN32_START_ADDRESS: i32 = 9;
const HWND_MESSAGE: isize = -3;
const MODULE_NAME: &str = "discord_utils.node";

/// A raw input thread found (not yet suspended). Holds the open thread handle.
pub struct Hit {
    pub pid: u32,
    pub tid: u32,
    pub handle: OwnedHandle,
    /// (RVA inside module, module name) when the start address could be resolved.
    pub start: Option<(u32, String)>,
}

/// pid -> thread ids, from a single thread snapshot.
pub fn thread_table() -> HashMap<u32, Vec<u32>> {
    let mut map: HashMap<u32, Vec<u32>> = HashMap::new();
    let snap = match unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) } {
        Ok(h) => OwnedHandle(h),
        Err(_) => return map,
    };
    let mut e = THREADENTRY32::default();
    e.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
    unsafe {
        if Thread32First(snap.0, &mut e).is_ok() {
            loop {
                map.entry(e.th32OwnerProcessID).or_default().push(e.th32ThreadID);
                if Thread32Next(snap.0, &mut e).is_err() {
                    break;
                }
            }
        }
    }
    map
}

/// (pid, tid) of every window with class "raw_input" (top-level and message-only).
pub fn raw_input_windows() -> HashSet<(u32, u32)> {
    // Class "raw_input" per spec; newer builds use e.g. "DiscordRawInputSink", so any class
    // containing "rawinput" (ignoring case and underscores) counts.
    all_windows()
        .into_iter()
        .filter(|(_, _, c)| c.to_lowercase().replace('_', "").contains("rawinput"))
        .map(|(p, t, _)| (p, t))
        .collect()
}

pub struct Module {
    pub base: usize,
    pub size: usize,
    pub name: String,
}

/// Module list via ToolHelp. Note: this makes the OS open the process internally with
/// broader rights than ours; it works for same-user processes without elevation.
pub fn modules(pid: u32) -> Vec<Module> {
    let mut out = Vec::new();
    let snap = match unsafe {
        CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid)
    } {
        Ok(h) => OwnedHandle(h),
        Err(_) => return out,
    };
    let mut e = MODULEENTRY32W::default();
    e.dwSize = std::mem::size_of::<MODULEENTRY32W>() as u32;
    unsafe {
        if Module32FirstW(snap.0, &mut e).is_ok() {
            loop {
                out.push(Module {
                    base: e.modBaseAddr as usize,
                    size: e.modBaseSize as usize,
                    name: from_wide(&e.szModule),
                });
                if Module32NextW(snap.0, &mut e).is_err() {
                    break;
                }
            }
        }
    }
    out
}

pub fn module_of(mods: &[Module], addr: usize) -> Option<&Module> {
    mods.iter().find(|m| addr >= m.base && addr < m.base + m.size)
}

pub fn thread_description(h: &OwnedHandle) -> String {
    let mut p: *mut u16 = std::ptr::null_mut();
    unsafe {
        if GetThreadDescription(h.0 .0 as *mut c_void, &mut p) < 0 || p.is_null() {
            return String::new();
        }
        let mut len = 0usize;
        while *p.add(len) != 0 && len < 1024 {
            len += 1;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
        LocalFree(p as *mut c_void);
        s
    }
}

/// None when the query is denied with our limited rights (method b is then skipped).
pub fn start_address(h: &OwnedHandle) -> Option<usize> {
    let mut addr: usize = 0;
    let mut ret = 0u32;
    let status = unsafe {
        NtQueryInformationThread(
            h.0 .0 as *mut c_void,
            THREAD_QUERY_SET_WIN32_START_ADDRESS,
            &mut addr as *mut usize as *mut c_void,
            std::mem::size_of::<usize>() as u32,
            &mut ret,
        )
    };
    if status >= 0 && addr != 0 {
        Some(addr)
    } else {
        None
    }
}

#[link(name = "ntdll")]
extern "system" {
    fn NtQuerySystemInformation(class: i32, buf: *mut c_void, len: u32, ret_len: *mut u32) -> i32;
}

#[link(name = "user32")]
extern "system" {
    fn GetClassNameW(hwnd: isize, buf: *mut u16, max: i32) -> i32;
}

fn rd(buf: &[u8], off: usize, n: usize) -> u64 {
    let mut v = [0u8; 8];
    match buf.get(off..off + n) {
        Some(s) => v[..n].copy_from_slice(s),
        None => return 0,
    }
    u64::from_le_bytes(v)
}

/// (pid, tid) -> Win32 start address from SystemExtendedProcessInformation (class 57).
/// Needs no thread handle, so it works where a limited handle is denied the query.
pub fn extended_starts() -> HashMap<(u32, u32), usize> {
    let mut map = HashMap::new();
    let mut len: usize = 1 << 20;
    let buf = loop {
        let mut buf = vec![0u8; len];
        let mut ret = 0u32;
        let st = unsafe {
            NtQuerySystemInformation(57, buf.as_mut_ptr() as *mut c_void, len as u32, &mut ret)
        };
        if st == 0xC000_0004u32 as i32 {
            len = (ret as usize).max(len * 2) + 65536;
            if len > (256 << 20) {
                return map;
            }
            continue;
        }
        if st < 0 {
            return map;
        }
        break buf;
    };
    // x64 layouts: SYSTEM_PROCESS_INFORMATION header 0x100, extended thread entry 0x88.
    let mut off = 0usize;
    while off + 0x100 <= buf.len() {
        let next = rd(&buf, off, 4) as usize;
        let n = rd(&buf, off + 4, 4) as usize;
        let pid = rd(&buf, off + 0x50, 8) as u32;
        for i in 0..n {
            let t = off + 0x100 + i * 0x88;
            if t + 0x88 > buf.len() {
                break;
            }
            let tid = rd(&buf, t + 0x30, 8) as u32;
            let a = rd(&buf, t + 0x60, 8) as usize;
            if a != 0 {
                map.insert((pid, tid), a);
            }
        }
        if next == 0 {
            break;
        }
        off += next;
    }
    map
}

/// Every top-level and message-only window as (pid, tid, class name).
pub fn all_windows() -> Vec<(u32, u32, String)> {
    let mut out = Vec::new();
    for parent in [0isize, HWND_MESSAGE] {
        let mut after = 0isize;
        for _ in 0..8192 {
            let h = unsafe { FindWindowExW(parent, after, std::ptr::null(), std::ptr::null()) };
            if h == 0 {
                break;
            }
            let mut pid = 0u32;
            let tid = unsafe { GetWindowThreadProcessId(h, &mut pid) };
            let mut buf = [0u16; 256];
            let n = unsafe { GetClassNameW(h, buf.as_mut_ptr(), 256) };
            let class = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
            out.push((pid, tid, class));
            after = h;
        }
    }
    out
}

/// One system-wide view taken per scan cycle.
pub struct Snapshot {
    pub threads: HashMap<u32, Vec<u32>>,
    pub wins: HashSet<(u32, u32)>,
    /// Extended-info start addresses, only fetched if a handle query is denied.
    starts: OnceCell<HashMap<(u32, u32), usize>>,
}

impl Snapshot {
    pub fn take() -> Snapshot {
        let threads = thread_table();
        // Forget cached module lists of processes that no longer exist.
        if let Some(map) = lock(&MOD_CACHE).as_mut() {
            map.retain(|pid, _| threads.contains_key(pid));
        }
        Snapshot { threads, wins: raw_input_windows(), starts: OnceCell::new() }
    }

    fn start_of(&self, pid: u32, tid: u32) -> Option<usize> {
        self.starts.get_or_init(extended_starts).get(&(pid, tid)).copied()
    }
}

/// Per-process module lists, refreshed only when an address is not covered by the cache.
static MOD_CACHE: Mutex<Option<HashMap<u32, Vec<Module>>>> = Mutex::new(None);

fn lookup_module(pid: u32, addr: usize, refreshed: &mut bool) -> Option<(u32, String)> {
    let mut guard = lock(&MOD_CACHE);
    let map = guard.get_or_insert_with(HashMap::new);
    if let Some(list) = map.get(&pid) {
        if let Some(m) = module_of(list, addr) {
            return Some(((addr - m.base) as u32, m.name.clone()));
        }
    }
    if *refreshed {
        return None;
    }
    *refreshed = true;
    let list = modules(pid);
    let found = module_of(&list, addr).map(|m| ((addr - m.base) as u32, m.name.clone()));
    map.insert(pid, list);
    found
}

/// Opens with THREAD_QUERY_INFORMATION when allowed (start address query), otherwise
/// falls back to the limited rights.
pub fn open_thread(tid: u32) -> Option<OwnedHandle> {
    unsafe {
        OpenThread(
            THREAD_SUSPEND_RESUME | THREAD_QUERY_LIMITED_INFORMATION | THREAD_QUERY_INFORMATION,
            false,
            tid,
        )
        .or_else(|_| OpenThread(THREAD_SUSPEND_RESUME | THREAD_QUERY_LIMITED_INFORMATION, false, tid))
        .ok()
        .map(OwnedHandle)
    }
}

/// Start address resolved to (rva, module name) using the best available source.
pub fn resolve_start(
    pid: u32,
    tid: u32,
    h: &OwnedHandle,
    snap: &Snapshot,
    refreshed: &mut bool,
) -> Option<(u32, String)> {
    let addr = start_address(h).or_else(|| snap.start_of(pid, tid))?;
    lookup_module(pid, addr, refreshed)
}

/// Examines every thread of `pid` (tracked ones included) and applies the spec's fallback
/// chain: tier a (description), else b (start address in discord_utils.node), else c
/// (raw_input window). Returns only the not-yet-tracked members of the first non-empty tier.
pub fn scan(pid: u32, snap: &Snapshot) -> Vec<Hit> {
    let tids: &[u32] = snap.threads.get(&pid).map(|v| v.as_slice()).unwrap_or(&[]);
    let wins = &snap.wins;
    struct Cand {
        hit: Hit,
        a: bool,
        b: bool,
        c: bool,
    }
    let mut cands: Vec<Cand> = Vec::new();
    let mut refreshed = false;

    for &tid in tids {
        let Some(handle) = open_thread(tid) else { continue };

        let a = thread_description(&handle).to_lowercase().contains("rawinput");
        let c = wins.contains(&(pid, tid));
        let start_info = resolve_start(pid, tid, &handle, snap, &mut refreshed);
        let b = start_info
            .as_ref()
            .map(|(_, m)| m.eq_ignore_ascii_case(MODULE_NAME))
            .unwrap_or(false);
        if a || b || c {
            cands.push(Cand { hit: Hit { pid, tid, handle, start: start_info }, a, b, c });
        }
    }

    let tier: fn(&Cand) -> bool = if cands.iter().any(|c| c.a) {
        |c| c.a
    } else if cands.iter().any(|c| c.b) {
        |c| c.b
    } else {
        |c| c.c
    };
    cands
        .into_iter()
        .filter(|c| tier(c) && !tracker::is_tracked(pid, c.hit.tid))
        .map(|c| c.hit)
        .collect()
}
