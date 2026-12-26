//! Operating system integration for RGB conflicts, desktop signals, sign-in startup
//! and privacy-scrubbed diagnostics.

use crate::config::{AppConfig, default_data_dir};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

#[cfg(target_os = "linux")]
mod linux;

// ------------------------------------------------------------------ Conflicting RGB software

struct KnownConflict {
    exe: &'static str,
    name: &'static str,
    conflicts_with: &'static str,
    is_service: bool,
    path_must_have: Option<&'static str>,
    only_for_vendor: Option<&'static str>,
}

const KNOWN_CONFLICTS: &[KnownConflict] = &[
    KnownConflict {
        exe: "signalrgb.exe",
        name: "SignalRGB",
        conflicts_with: "lighting on every device",
        is_service: false,
        path_must_have: None,
        only_for_vendor: None,
    },
    KnownConflict {
        exe: "signalrgblauncher.exe",
        name: "SignalRGB",
        conflicts_with: "lighting on every device",
        is_service: false,
        path_must_have: None,
        only_for_vendor: None,
    },
    KnownConflict {
        exe: "icue.exe",
        name: "Corsair iCUE",
        conflicts_with: "Corsair lighting and fans",
        is_service: false,
        path_must_have: None,
        only_for_vendor: None,
    },
    KnownConflict {
        exe: "nzxt cam.exe",
        name: "NZXT CAM",
        conflicts_with: "the NZXT hub's lighting and fans",
        is_service: false,
        path_must_have: None,
        only_for_vendor: None,
    },
    KnownConflict {
        exe: "lightingservice.exe",
        name: "ASUS Aura service",
        conflicts_with: "motherboard lighting",
        is_service: true,
        path_must_have: None,
        only_for_vendor: None,
    },
    KnownConflict {
        exe: "armourycrate.exe",
        name: "ASUS Armoury Crate",
        conflicts_with: "motherboard lighting",
        is_service: false,
        path_must_have: None,
        only_for_vendor: None,
    },
    KnownConflict {
        exe: "armourycrate.service.exe",
        name: "ASUS Armoury Crate",
        conflicts_with: "motherboard lighting",
        is_service: true,
        path_must_have: None,
        only_for_vendor: None,
    },
    KnownConflict {
        exe: "rgbfusion.exe",
        name: "Gigabyte RGB Fusion",
        conflicts_with: "Gigabyte graphics card and board lighting",
        is_service: false,
        path_must_have: None,
        only_for_vendor: None,
    },
    KnownConflict {
        exe: "gcc.exe",
        name: "Gigabyte Control Center",
        conflicts_with: "Gigabyte graphics card and board lighting",
        is_service: false,
        path_must_have: Some("gigabyte"),
        only_for_vendor: None,
    },
    KnownConflict {
        exe: "mysticlight.exe",
        name: "MSI Mystic Light",
        conflicts_with: "MSI board lighting",
        is_service: false,
        path_must_have: None,
        only_for_vendor: None,
    },
    KnownConflict {
        exe: "msi.centralserver.exe",
        name: "MSI Center",
        conflicts_with: "MSI board lighting",
        is_service: true,
        path_must_have: None,
        only_for_vendor: None,
    },
    KnownConflict {
        exe: "lconnect3.exe",
        name: "Lian Li L-Connect",
        conflicts_with: "Lian Li fans and lighting",
        is_service: false,
        path_must_have: None,
        only_for_vendor: None,
    },
    KnownConflict {
        exe: "l-connect 3.exe",
        name: "Lian Li L-Connect",
        conflicts_with: "Lian Li fans and lighting",
        is_service: false,
        path_must_have: None,
        only_for_vendor: None,
    },
    KnownConflict {
        exe: "ledkeeper2.exe",
        name: "MSI Mystic Light",
        conflicts_with: "MSI board and graphics card lighting",
        is_service: false,
        path_must_have: None,
        only_for_vendor: None,
    },
    KnownConflict {
        exe: "polychrome rgb.exe",
        name: "ASRock Polychrome",
        conflicts_with: "ASRock board lighting",
        is_service: false,
        path_must_have: None,
        only_for_vendor: None,
    },
    KnownConflict {
        exe: "lghub.exe",
        name: "Logitech G HUB",
        conflicts_with: "Logitech keyboard and mouse lighting",
        is_service: false,
        path_must_have: None,
        only_for_vendor: Some("logitech"),
    },
    KnownConflict {
        exe: "lghub_agent.exe",
        name: "Logitech G HUB",
        conflicts_with: "Logitech keyboard and mouse lighting",
        is_service: false,
        path_must_have: None,
        only_for_vendor: Some("logitech"),
    },
    KnownConflict {
        exe: "steelseriesgg.exe",
        name: "SteelSeries GG",
        conflicts_with: "SteelSeries keyboard and mouse lighting",
        is_service: false,
        path_must_have: None,
        only_for_vendor: Some("steelseries"),
    },
    KnownConflict {
        exe: "steelseriesengine.exe",
        name: "SteelSeries GG",
        conflicts_with: "SteelSeries keyboard and mouse lighting",
        is_service: false,
        path_must_have: None,
        only_for_vendor: Some("steelseries"),
    },
    KnownConflict {
        exe: "steelseriesengine3.exe",
        name: "SteelSeries Engine",
        conflicts_with: "SteelSeries keyboard and mouse lighting",
        is_service: false,
        path_must_have: None,
        only_for_vendor: Some("steelseries"),
    },
    #[cfg(target_os = "linux")]
    linux::EXTERNAL_OPENRGB,
    #[cfg(target_os = "linux")]
    linux::COOLERCONTROL,
    #[cfg(target_os = "linux")]
    linux::CKB_NEXT,
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictingApp {
    pub name: String,
    pub conflicts_with: String,
    pub exes: Vec<String>,
    pub is_service: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CloseConflictResult {
    pub closed: Vec<String>,
    pub failed: Vec<String>,
    pub services: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WindowsDynamicLightingState {
    pub ambient_lighting_enabled: bool,
    pub controlled_by_foreground: bool,
}

/// Pure helper that converts a queried Windows 11 Dynamic Lighting state into a `ConflictingApp`
/// warning when `ambient_lighting_enabled` is true AND `lit_vendors` is `Some` and non-empty
/// (keeping unit tests and `lit_vendors: None` diagnostics scans deterministic across hosts).
pub fn windows_dynamic_lighting_conflict_for_state(
    state: WindowsDynamicLightingState,
    lit_vendors: Option<&[&str]>,
) -> Option<ConflictingApp> {
    if !state.ambient_lighting_enabled || !lit_vendors.is_some_and(|v| !v.is_empty()) {
        return None;
    }
    let conflicts_with = if !state.controlled_by_foreground {
        "compatible RGB devices (foreground app control is off in Windows Dynamic Lighting)"
            .to_string()
    } else {
        "compatible RGB devices while Airglow runs in the background".to_string()
    };
    Some(ConflictingApp {
        name: "Windows Dynamic Lighting".to_string(),
        conflicts_with,
        exes: Vec::new(),
        is_service: true,
    })
}

/// Queries `HKCU\Software\Microsoft\Lighting` (`AmbientLightingEnabled` and `ControlledByForeground`).
pub fn query_windows_dynamic_lighting() -> WindowsDynamicLightingState {
    #[cfg(windows)]
    {
        win_reg::read_dynamic_lighting_state()
    }
    #[cfg(not(windows))]
    {
        WindowsDynamicLightingState::default()
    }
}

/// Checks whether Windows 11 native Dynamic Lighting is enabled and actively competing with
/// Airglow's lit hardware (`lit_vendors` must be `Some` and non-empty).
pub fn detect_windows_dynamic_lighting_conflict(
    lit_vendors: Option<&[&str]>,
) -> Option<ConflictingApp> {
    if !lit_vendors.is_some_and(|v| !v.is_empty()) {
        return None;
    }
    windows_dynamic_lighting_conflict_for_state(query_windows_dynamic_lighting(), lit_vendors)
}

#[inline]
fn contains_ascii_icase(haystack: &str, needle_lower: &str) -> bool {
    let hb = haystack.as_bytes();
    let nb = needle_lower.as_bytes();
    if nb.is_empty() {
        return true;
    }
    if hb.len() < nb.len() {
        return false;
    }
    hb.windows(nb.len()).any(|w| w.eq_ignore_ascii_case(nb))
}

fn path_matches(entry: &KnownConflict, exe_path: Option<&Path>) -> bool {
    #[cfg(target_os = "linux")]
    if entry.exe == linux::EXTERNAL_OPENRGB.exe {
        return linux::external_openrgb(exe_path);
    }
    match entry.path_must_have {
        None => true,
        Some(needle) => exe_path
            .and_then(|p| p.to_str())
            .is_some_and(|s| contains_ascii_icase(s, needle)),
    }
}

#[cfg(windows)]
mod win_proc {
    use super::{
        CloseConflictResult, ConflictingApp, KNOWN_CONFLICTS, KnownConflict, contains_ascii_icase,
    };
    use std::collections::{BTreeMap, BTreeSet, HashSet};
    use std::ffi::c_void;
    use std::path::PathBuf;
    use std::sync::{Mutex, OnceLock};

    const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
    const INVALID_HANDLE_VALUE: *mut c_void = -1isize as *mut c_void;
    const PROCESS_TERMINATE: u32 = 0x0001;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const MAX_PATH: usize = 260;

    const fn build_conflict_masks() -> (u64, u32) {
        let mut len_mask = 0u64;
        let mut first_mask = 0u32;
        let mut i = 0;
        while i < KNOWN_CONFLICTS.len() {
            let bytes = KNOWN_CONFLICTS[i].exe.as_bytes();
            if bytes.len() < 64 {
                len_mask |= 1u64 << bytes.len();
            }
            if !bytes.is_empty() {
                let b = bytes[0];
                if b >= b'a' && b <= b'z' {
                    first_mask |= 1u32 << (b - b'a');
                }
            }
            i += 1;
        }
        (len_mask, first_mask)
    }

    const CONFLICT_MASKS: (u64, u32) = build_conflict_masks();

    #[inline]
    fn may_match_conflict(wide: &[u16]) -> bool {
        let len = wide.len();
        if len == 0 || len >= 64 || (CONFLICT_MASKS.0 & (1u64 << len)) == 0 {
            return false;
        }
        let first = wide[0];
        if first >= 128 {
            return false;
        }
        let lc = (first as u8).to_ascii_lowercase();
        lc.is_ascii_lowercase() && (CONFLICT_MASKS.1 & (1u32 << (lc - b'a'))) != 0
    }

    #[cfg(target_pointer_width = "64")]
    mod nt_proc {
        use core::ffi::c_void;

        const SYSTEM_PROCESS_INFORMATION_CLASS: u32 = 5;
        const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004u32 as i32;

        #[repr(C)]
        struct UnicodeString {
            length: u16,
            maximum_length: u16,
            _pad: u32,
            buffer: *const u16,
        }

        #[repr(C)]
        struct SystemProcessInformation {
            next_entry_offset: u32,
            number_of_threads: u32,
            _reserved1: [u8; 48],
            image_name: UnicodeString,
            base_priority: i32,
            _pad_pid: u32,
            unique_process_id: usize,
        }

        #[link(name = "ntdll")]
        unsafe extern "system" {
            fn NtQuerySystemInformation(
                system_information_class: u32,
                system_information: *mut c_void,
                system_information_length: u32,
                return_length: *mut u32,
            ) -> i32;
        }

        /// Queries the live process list into `buf` via `NtQuerySystemInformation(SystemProcessInformation)`
        /// (0 kernel handles, reuses caller buffer) and invokes `visit(pid, image_name_utf16)` for each entry.
        pub fn for_each_process<F: FnMut(u32, &[u16])>(buf: &mut Vec<u8>, mut visit: F) -> bool {
            if buf.len() < 256 * 1024 {
                buf.resize(256 * 1024, 0);
            }
            let mut ret_len = 0u32;
            let mut status = -1i32;
            for _ in 0..5 {
                let cap_u32 = u32::try_from(buf.len()).unwrap_or(u32::MAX);
                status = unsafe {
                    NtQuerySystemInformation(
                        SYSTEM_PROCESS_INFORMATION_CLASS,
                        buf.as_mut_ptr() as *mut c_void,
                        cap_u32,
                        &mut ret_len,
                    )
                };
                if status >= 0 {
                    break;
                }
                if status != STATUS_INFO_LENGTH_MISMATCH {
                    return false;
                }
                let needed = (ret_len as usize).max(buf.len().saturating_mul(2)) + 65_536;
                // Safety cap against pathological allocation.
                if needed > 64 * 1024 * 1024 {
                    return false;
                }
                buf.resize(needed, 0);
            }
            if status < 0 {
                return false;
            }
            let valid_len = (ret_len as usize).min(buf.len());
            let base_ptr = buf.as_ptr() as usize;
            let end_ptr = base_ptr.saturating_add(valid_len);
            let hdr_size = std::mem::size_of::<SystemProcessInformation>();
            let mut offset = 0usize;

            while offset.saturating_add(hdr_size) <= valid_len {
                // SAFETY: `offset + hdr_size <= valid_len <= buf.len()`; use `read_unaligned`
                // so alignment is guaranteed regardless of entry offset.
                let info = unsafe {
                    std::ptr::read_unaligned(
                        buf.as_ptr().add(offset) as *const SystemProcessInformation
                    )
                };
                let byte_len = info.image_name.length as usize;
                let str_ptr = info.image_name.buffer as usize;
                if byte_len >= 2
                    && (byte_len & 1) == 0
                    && str_ptr != 0
                    && (str_ptr & 1) == 0
                    && str_ptr >= base_ptr
                    && str_ptr.saturating_add(byte_len) <= end_ptr
                {
                    let wide = unsafe {
                        std::slice::from_raw_parts(info.image_name.buffer, byte_len / 2)
                    };
                    visit(info.unique_process_id as u32, wide);
                }
                if info.next_entry_offset == 0 {
                    break;
                }
                offset = match offset.checked_add(info.next_entry_offset as usize) {
                    Some(next) if next > offset => next,
                    _ => break,
                };
            }
            true
        }
    }

    #[repr(C)]
    struct ProcessEntry32W {
        dw_size: u32,
        cnt_usage: u32,
        th32_process_id: u32,
        th32_default_heap_id: usize,
        th32_module_id: u32,
        cnt_threads: u32,
        th32_parent_process_id: u32,
        pc_pri_class_base: i32,
        dw_flags: u32,
        sz_exe_file: [u16; MAX_PATH],
    }

    impl Default for ProcessEntry32W {
        fn default() -> Self {
            Self {
                dw_size: std::mem::size_of::<Self>() as u32,
                cnt_usage: 0,
                th32_process_id: 0,
                th32_default_heap_id: 0,
                th32_module_id: 0,
                cnt_threads: 0,
                th32_parent_process_id: 0,
                pc_pri_class_base: 0,
                dw_flags: 0,
                sz_exe_file: [0u16; MAX_PATH],
            }
        }
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateToolhelp32Snapshot(dw_flags: u32, th32_process_id: u32) -> *mut c_void;
        fn Process32FirstW(h_snapshot: *mut c_void, lppe: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(h_snapshot: *mut c_void, lppe: *mut ProcessEntry32W) -> i32;
        fn OpenProcess(
            dw_desired_access: u32,
            b_inherit_handle: i32,
            dw_process_id: u32,
        ) -> *mut c_void;
        fn QueryFullProcessImageNameW(
            h_process: *mut c_void,
            dw_flags: u32,
            lp_exe_name: *mut u16,
            lpdw_size: *mut u32,
        ) -> i32;
        fn TerminateProcess(h_process: *mut c_void, u_exit_code: u32) -> i32;
        fn CloseHandle(h_object: *mut c_void) -> i32;
    }

    struct HandleGuard(*mut c_void);

    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    #[inline]
    fn wide_str_slice(buf: &[u16]) -> &[u16] {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        &buf[..len]
    }

    #[inline]
    fn wide_eq_ascii_lower(wide: &[u16], ascii_lower: &str) -> bool {
        let ab = ascii_lower.as_bytes();
        if wide.len() != ab.len() {
            return false;
        }
        wide.iter()
            .zip(ab.iter())
            .all(|(&w, &a)| w < 128 && (w as u8).to_ascii_lowercase() == a)
    }

    #[inline]
    fn wide_eq_lower_str(wide: &[u16], lower_target: &str) -> bool {
        if lower_target.is_ascii() {
            wide_eq_ascii_lower(wide, lower_target)
        } else {
            String::from_utf16_lossy(wide).to_ascii_lowercase() == lower_target
        }
    }

    fn query_process_image_path(pid: u32) -> Option<PathBuf> {
        if pid == 0 {
            return None;
        }
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return None;
        }
        let _guard = HandleGuard(handle);
        image_path_of(handle).map(PathBuf::from)
    }

    /// Full image path of an open process handle (needs `PROCESS_QUERY_LIMITED_INFORMATION`).
    fn image_path_of(handle: *mut c_void) -> Option<String> {
        let mut buf = [0u16; 1024];
        let mut size = buf.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size) };
        if ok == 0 || size == 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..size as usize]))
    }

    fn wide_path_contains_ascii_lower(pid: u32, needle_lower: &str) -> bool {
        let Some(path) = query_process_image_path(pid) else {
            return false;
        };
        path.to_str()
            .is_some_and(|s| contains_ascii_icase(s, needle_lower))
    }

    fn for_each_running_process<F: FnMut(u32, &[u16])>(mut visit: F) {
        #[cfg(target_pointer_width = "64")]
        {
            static NT_BUF: OnceLock<Mutex<Vec<u8>>> = OnceLock::new();
            let lock = NT_BUF.get_or_init(|| Mutex::new(Vec::new()));
            if let Ok(mut guard) = lock.lock()
                && nt_proc::for_each_process(&mut guard, &mut visit)
            {
                return;
            }
        }

        // Fallback via Toolhelp32 if NtQuerySystemInformation is unavailable or contended.
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap.is_null() || snap == INVALID_HANDLE_VALUE {
            return;
        }
        let _snap_guard = HandleGuard(snap);
        let mut entry = ProcessEntry32W::default();
        let mut ok = unsafe { Process32FirstW(snap, &mut entry) };
        while ok != 0 {
            let wide = wide_str_slice(&entry.sz_exe_file);
            if !wide.is_empty() {
                visit(entry.th32_process_id, wide);
            }
            ok = unsafe { Process32NextW(snap, &mut entry) };
        }
    }

    /// Single-pass Windows process scan (`NtQuerySystemInformation` with Toolhelp32 fallback)
    /// that collects optional running exe names (all exes, or only those in `watched_exes_lower`)
    /// and/or detects conflicting RGB apps, opening ZERO `OpenProcess` handles for ordinary
    /// processes and retaining ZERO kernel handles.
    pub fn scan_processes(
        collect_all_exes: bool,
        watched_exes_lower: Option<&[String]>,
        check_conflicts: bool,
        lit_vendors: Option<&[&str]>,
    ) -> (Option<HashSet<String>>, Option<Vec<ConflictingApp>>) {
        let want_exes = collect_all_exes || watched_exes_lower.is_some();
        if !want_exes && !check_conflicts {
            return (None, None);
        }

        let mut exes = want_exes.then(|| {
            let cap = if collect_all_exes {
                256
            } else {
                watched_exes_lower.map_or(0, |w| w.len())
            };
            HashSet::with_capacity(cap)
        });
        let mut matched_conflicts = [false; KNOWN_CONFLICTS.len()];
        let mut ascii_buf = [0u8; MAX_PATH];

        for_each_running_process(|pid, wide| {
            let mut lowered_ascii: Option<&str> = None;
            if let Some(ref mut set) = exes {
                if collect_all_exes {
                    if wide.len() <= ascii_buf.len() {
                        let mut is_ascii = true;
                        for (dst, &w) in ascii_buf[..wide.len()].iter_mut().zip(wide.iter()) {
                            if w < 128 {
                                *dst = (w as u8).to_ascii_lowercase();
                            } else {
                                is_ascii = false;
                                break;
                            }
                        }
                        if is_ascii {
                            // SAFETY: all bytes are verified ASCII (< 128), hence valid UTF-8.
                            let lower = unsafe {
                                std::str::from_utf8_unchecked(&ascii_buf[..wide.len()])
                            };
                            lowered_ascii = Some(lower);
                            if !set.contains(lower) {
                                set.insert(lower.to_string());
                            }
                        } else {
                            let lower = String::from_utf16_lossy(wide).to_ascii_lowercase();
                            set.insert(lower);
                        }
                    } else {
                        let lower = String::from_utf16_lossy(wide).to_ascii_lowercase();
                        set.insert(lower);
                    }
                } else if let Some(targets) = watched_exes_lower {
                    for target in targets {
                        if !set.contains(target.as_str()) && wide_eq_lower_str(wide, target) {
                            set.insert(target.clone());
                        }
                    }
                }
            }

            if check_conflicts && may_match_conflict(wide) {
                for (idx, conflict) in KNOWN_CONFLICTS.iter().enumerate() {
                    if matched_conflicts[idx] {
                        continue;
                    }
                    let eq = match lowered_ascii {
                        Some(lower) => lower == conflict.exe,
                        None => wide_eq_ascii_lower(wide, conflict.exe),
                    };
                    if !eq {
                        continue;
                    }
                    if let Some(vendor) = conflict.only_for_vendor
                        && let Some(lit) = lit_vendors
                        && !lit.iter().any(|v| v.eq_ignore_ascii_case(vendor))
                    {
                        continue;
                    }
                    if let Some(needle) = conflict.path_must_have
                        && !wide_path_contains_ascii_lower(pid, needle)
                    {
                        continue;
                    }
                    matched_conflicts[idx] = true;
                }
            }
        });

        let conflicts = check_conflicts.then(|| {
            let mut found: BTreeMap<&'static str, ConflictingApp> = BTreeMap::new();
            for (idx, conflict) in KNOWN_CONFLICTS.iter().enumerate() {
                if !matched_conflicts[idx] {
                    continue;
                }
                let app = found.entry(conflict.name).or_insert_with(|| ConflictingApp {
                    name: conflict.name.to_string(),
                    conflicts_with: conflict.conflicts_with.to_string(),
                    exes: Vec::new(),
                    is_service: false,
                });
                if !app.exes.iter().any(|e| e == conflict.exe) {
                    app.exes.push(conflict.exe.to_string());
                }
                app.is_service |= conflict.is_service;
            }
            if let Some(dyn_light) = super::detect_windows_dynamic_lighting_conflict(lit_vendors) {
                found
                    .entry("Windows Dynamic Lighting")
                    .or_insert(dyn_light);
            }
            found.into_values().collect()
        });

        (exes, conflicts)
    }

    pub fn close_matching(targets: &[&KnownConflict]) -> CloseConflictResult {
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap.is_null() || snap == INVALID_HANDLE_VALUE {
            return CloseConflictResult::default();
        }
        let _snap_guard = HandleGuard(snap);

        let mut closed = Vec::new();
        let mut failed = Vec::new();
        let mut services = BTreeSet::new();

        let mut entry = ProcessEntry32W::default();
        let mut ok = unsafe { Process32FirstW(snap, &mut entry) };
        while ok != 0 {
            let wide = wide_str_slice(&entry.sz_exe_file);
            if let Some(&conflict) = targets.iter().find(|c| wide_eq_ascii_lower(wide, c.exe)) {
                let exe_name = String::from_utf16_lossy(wide);
                if conflict.is_service {
                    services.insert(exe_name);
                } else {
                    match terminate_if_still_matches(entry.th32_process_id, conflict) {
                        Some(true) => closed.push(exe_name),
                        Some(false) => failed.push(exe_name),
                        None => {} // a different process now, or the path rule doesn't match
                    }
                }
            }
            ok = unsafe { Process32NextW(snap, &mut entry) };
        }

        CloseConflictResult {
            closed,
            failed,
            services: services.into_iter().collect(),
        }
    }

    /// Opens `pid` once for both checking and terminating, so the identity check and the kill
    /// apply to the same process even if the PID is reused in between. Returns `None` when the
    /// process no longer matches `conflict` (skip), otherwise whether it was terminated.
    fn terminate_if_still_matches(pid: u32, conflict: &KnownConflict) -> Option<bool> {
        if pid == 0 {
            return None;
        }
        let handle =
            unsafe { OpenProcess(PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return Some(false);
        }
        let _guard = HandleGuard(handle);
        let Some(path) = image_path_of(handle) else {
            return Some(false);
        };
        let file_name = path.rsplit(['\\', '/']).next().unwrap_or(&path);
        if !file_name.eq_ignore_ascii_case(conflict.exe) {
            return None;
        }
        if let Some(needle) = conflict.path_must_have
            && !contains_ascii_icase(&path, needle)
        {
            return None;
        }
        Some(unsafe { TerminateProcess(handle, 1) } != 0)
    }
}

#[cfg(windows)]
pub(crate) fn scan_processes_win32(
    collect_all_exes: bool,
    watched_exes_lower: Option<&[String]>,
    check_conflicts: bool,
    lit_vendors: Option<&[&str]>,
) -> (
    Option<std::collections::HashSet<String>>,
    Option<Vec<ConflictingApp>>,
) {
    win_proc::scan_processes(
        collect_all_exes,
        watched_exes_lower,
        check_conflicts,
        lit_vendors,
    )
}

/// Detects running RGB software that may conflict with Airglow's device control.
///
/// Pass `lit_vendors = Some(&["logitech", ...])` to suppress peripheral apps whose brand
/// is not currently lit by Airglow; pass `None` to report every running conflict (diagnostics).
pub fn detect_conflicting_apps(lit_vendors: Option<&[&str]>) -> Vec<ConflictingApp> {
    #[cfg(windows)]
    {
        win_proc::scan_processes(false, None, true, lit_vendors)
            .1
            .unwrap_or_default()
    }
    #[cfg(not(windows))]
    {
        let mut sys = System::new();
        detect_conflicting_apps_with_system(&mut sys, lit_vendors)
    }
}

/// Detects conflicting RGB apps using a persistent caller-owned `sysinfo::System`.
/// Refreshes process names first and only queries full `exe()` paths for processes whose name
/// matches a `KNOWN_CONFLICTS` entry with `path_must_have` (such as `gcc.exe`).
pub fn detect_conflicting_apps_with_system(
    sys: &mut System,
    lit_vendors: Option<&[&str]>,
) -> Vec<ConflictingApp> {
    #[cfg(target_os = "linux")]
    if linux::probes_disabled() {
        return Vec::new();
    }
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing(),
    );
    detect_conflicting_apps_from_refreshed_system(sys, lit_vendors)
}

/// Detects conflicting RGB apps from a `sysinfo::System` whose process list was just refreshed.
/// Queries `exe()` paths only for processes matching a `KNOWN_CONFLICTS` entry with `path_must_have`.
pub fn detect_conflicting_apps_from_refreshed_system(
    sys: &mut System,
    lit_vendors: Option<&[&str]>,
) -> Vec<ConflictingApp> {
    #[cfg(target_os = "linux")]
    if linux::probes_disabled() {
        return Vec::new();
    }
    let mut matched = [false; KNOWN_CONFLICTS.len()];
    let mut need_exe: Vec<(sysinfo::Pid, usize)> = Vec::new();

    for (&pid, proc_info) in sys.processes() {
        let raw_name = proc_info.name().to_string_lossy();
        for (idx, c) in KNOWN_CONFLICTS.iter().enumerate() {
            if matched[idx] || !raw_name.eq_ignore_ascii_case(c.exe) {
                continue;
            }
            if let Some(vendor) = c.only_for_vendor
                && let Some(lit) = lit_vendors
                && !lit.iter().any(|v| v.eq_ignore_ascii_case(vendor))
            {
                continue;
            }
            if c.path_must_have.is_some() {
                need_exe.push((pid, idx));
            } else {
                matched[idx] = true;
            }
        }
    }

    if !need_exe.is_empty() {
        let pids: Vec<sysinfo::Pid> = need_exe.iter().map(|&(pid, _)| pid).collect();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&pids),
            false,
            ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
        );
        for (pid, idx) in need_exe {
            if !matched[idx]
                && let Some(proc_info) = sys.process(pid)
                && path_matches(&KNOWN_CONFLICTS[idx], proc_info.exe())
            {
                matched[idx] = true;
            }
        }
    }

    let mut found: BTreeMap<&'static str, ConflictingApp> = BTreeMap::new();
    for (idx, entry) in KNOWN_CONFLICTS.iter().enumerate() {
        if !matched[idx] {
            continue;
        }
        let app = found.entry(entry.name).or_insert_with(|| ConflictingApp {
            name: entry.name.to_string(),
            conflicts_with: entry.conflicts_with.to_string(),
            exes: Vec::new(),
            is_service: false,
        });
        if !app.exes.iter().any(|e| e == entry.exe) {
            app.exes.push(entry.exe.to_string());
        }
        app.is_service |= entry.is_service;
    }
    if let Some(dyn_light) = detect_windows_dynamic_lighting_conflict(lit_vendors) {
        found
            .entry("Windows Dynamic Lighting")
            .or_insert(dyn_light);
    }
    found.into_values().collect()
}

/// Pure helper for conflict detection over a `(lowercase_exe_name, optional_full_path)` list.
pub fn detect_conflicting_apps_from_list(
    running: &[(String, Option<PathBuf>)],
    lit_vendors: Option<&[&str]>,
) -> Vec<ConflictingApp> {
    let mut found: BTreeMap<&'static str, ConflictingApp> = BTreeMap::new();
    for entry in KNOWN_CONFLICTS {
        if let (Some(lit), Some(vendor)) = (lit_vendors, entry.only_for_vendor)
            && !lit.iter().any(|v| v.eq_ignore_ascii_case(vendor))
        {
            continue;
        }
        let matched = running
            .iter()
            .any(|(exe, path)| exe == entry.exe && path_matches(entry, path.as_deref()));
        if !matched {
            continue;
        }
        let app = found.entry(entry.name).or_insert_with(|| ConflictingApp {
            name: entry.name.to_string(),
            conflicts_with: entry.conflicts_with.to_string(),
            exes: Vec::new(),
            is_service: false,
        });
        if !app.exes.iter().any(|e| e == entry.exe) {
            app.exes.push(entry.exe.to_string());
        }
        app.is_service |= entry.is_service;
    }
    found.into_values().collect()
}

/// Terminates running processes belonging to a known conflicting RGB product or executable name
/// (user-initiated). Windows services are left untouched and listed in `services`.
pub fn close_conflicting_process(name: &str) -> Result<CloseConflictResult> {
    let needle = name.trim();
    if needle.eq_ignore_ascii_case("Windows Dynamic Lighting") {
        return Ok(CloseConflictResult {
            closed: Vec::new(),
            failed: Vec::new(),
            services: vec!["Windows Dynamic Lighting".to_string()],
        });
    }
    let targets: Vec<&KnownConflict> = KNOWN_CONFLICTS
        .iter()
        .filter(|c| c.name.eq_ignore_ascii_case(needle) || c.exe.eq_ignore_ascii_case(needle))
        .collect();
    if targets.is_empty() {
        bail!("'{name}' isn't a known RGB app");
    }

    #[cfg(windows)]
    {
        Ok(win_proc::close_matching(&targets))
    }

    #[cfg(not(windows))]
    {
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing(),
        );
        let need_exe: Vec<sysinfo::Pid> = sys
            .processes()
            .iter()
            .filter_map(|(&pid, proc_info)| {
                let raw = proc_info.name().to_string_lossy();
                targets
                    .iter()
                    .any(|c| c.path_must_have.is_some() && raw.eq_ignore_ascii_case(c.exe))
                    .then_some(pid)
            })
            .collect();
        if !need_exe.is_empty() {
            sys.refresh_processes_specifics(
                ProcessesToUpdate::Some(&need_exe),
                false,
                ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet),
            );
        }

        let mut closed = Vec::new();
        let mut failed = Vec::new();
        let mut services = BTreeSet::new();

        for proc_info in sys.processes().values() {
            let raw = proc_info.name().to_string_lossy();
            let Some(entry) = targets.iter().find(|c| raw.eq_ignore_ascii_case(c.exe)) else {
                continue;
            };
            let exe_name = raw.into_owned();
            if !path_matches(entry, proc_info.exe()) {
                continue;
            }
            if entry.is_service {
                services.insert(exe_name);
                continue;
            }
            if proc_info.kill() {
                closed.push(exe_name);
            } else {
                failed.push(exe_name);
            }
        }

        Ok(CloseConflictResult {
            closed,
            failed,
            services: services.into_iter().collect(),
        })
    }
}

// ------------------------------------------------------------------ Desktop idle & lock detection

/// Seconds elapsed since the last keyboard or mouse input (`GetLastInputInfo` Win32 FFI).
#[cfg(windows)]
pub fn idle_seconds() -> f64 {
    #[repr(C)]
    struct LastInputInfo {
        cb_size: u32,
        dw_time: u32,
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetLastInputInfo(plii: *mut LastInputInfo) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetTickCount() -> u32;
    }

    let mut info = LastInputInfo {
        cb_size: std::mem::size_of::<LastInputInfo>() as u32,
        dw_time: 0,
    };
    let ok = unsafe { GetLastInputInfo(&mut info) };
    if ok == 0 {
        return 0.0;
    }
    let now = unsafe { GetTickCount() };
    now.wrapping_sub(info.dw_time) as f64 / 1000.0
}

#[cfg(target_os = "linux")]
pub fn idle_seconds() -> f64 {
    linux::idle_millis().map_or(0.0, |ms| f64::from(ms) / 1000.0)
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn idle_seconds() -> f64 {
    0.0
}

/// Returns `true` when the Windows lock screen or another secure desktop holds input
/// (`OpenInputDesktop` Win32 FFI).
#[cfg(windows)]
pub fn is_workstation_locked() -> bool {
    const DESKTOP_SWITCHDESKTOP: u32 = 0x0100;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn OpenInputDesktop(
            dw_flags: u32,
            f_inherit: i32,
            dw_desired_access: u32,
        ) -> *mut core::ffi::c_void;
        fn CloseDesktop(h_desktop: *mut core::ffi::c_void) -> i32;
    }

    let handle = unsafe { OpenInputDesktop(0, 0, DESKTOP_SWITCHDESKTOP) };
    if handle.is_null() {
        true
    } else {
        unsafe {
            CloseDesktop(handle);
        }
        false
    }
}

#[cfg(target_os = "linux")]
pub fn is_workstation_locked() -> bool {
    linux::locked_hint() == Some(true)
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn is_workstation_locked() -> bool {
    false
}

/// Lowercase executable filename of the currently focused foreground window, if readable.
#[cfg(windows)]
pub fn foreground_exe() -> Option<String> {
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetForegroundWindow() -> *mut core::ffi::c_void;
        fn GetWindowThreadProcessId(
            hwnd: *mut core::ffi::c_void,
            lpdw_process_id: *mut u32,
        ) -> u32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(
            dw_desired_access: u32,
            b_inherit_handle: i32,
            dw_process_id: u32,
        ) -> *mut core::ffi::c_void;
        fn QueryFullProcessImageNameW(
            h_process: *mut core::ffi::c_void,
            dw_flags: u32,
            lp_exe_name: *mut u16,
            lpdw_size: *mut u32,
        ) -> i32;
        fn CloseHandle(h_object: *mut core::ffi::c_void) -> i32;
    }

    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return None;
    }
    let mut pid: u32 = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if pid == 0 {
        return None;
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let mut buf = [0u16; 1024];
    let mut size = buf.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size) };
    unsafe {
        CloseHandle(handle);
    }
    if ok == 0 || size == 0 {
        return None;
    }
    let full = String::from_utf16_lossy(&buf[..size as usize]);
    Path::new(&full)
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
}

#[cfg(not(windows))]
pub fn foreground_exe() -> Option<String> {
    None
}

// ------------------------------------------------------------------ Start with Windows autostart

pub const AUTOSTART_REG_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const AUTOSTART_VALUE_NAME: &str = "Airglow";

/// Extracts the executable path from a Windows `Run` registry command string (quoted or unquoted).
pub fn extract_exe_path_from_command(cmd: &str) -> Option<PathBuf> {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('"') {
        let end = rest.find('"')?;
        let inner = rest[..end].trim();
        if inner.is_empty() {
            return None;
        }
        return Some(PathBuf::from(inner));
    }
    // Unquoted command: handle paths with spaces if they contain `.exe` followed by end/whitespace.
    let lower = trimmed.to_ascii_lowercase();
    let mut search_from = 0usize;
    while let Some(rel) = lower[search_from..].find(".exe") {
        let end = search_from + rel + 4;
        if end == trimmed.len()
            || trimmed[end..].starts_with(|c: char| c.is_ascii_whitespace())
        {
            let exe = trimmed[..end].trim();
            if !exe.is_empty() {
                return Some(PathBuf::from(exe));
            }
        }
        search_from = end;
    }
    trimmed
        .split_whitespace()
        .next()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// Decodes a Windows `Explorer\StartupApproved\Run` binary blob.
/// Windows marks user-disabled entries with an odd leading byte (e.g. `0x03`, `0x07`) and
/// enabled entries with an even leading byte (e.g. `0x02`, `0x06`). Missing/empty blobs mean enabled.
pub fn is_startup_approved_bytes_enabled(bytes: &[u8]) -> bool {
    bytes.first().is_none_or(|&b| (b & 1) == 0)
}

fn normalize_path_for_compare(path: &Path) -> String {
    let s = path.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    s.replace('/', "\\").to_ascii_lowercase()
}

fn is_temp_or_archive_exe_path(path: &Path, temp_dir: Option<&Path>) -> bool {
    let norm = normalize_path_for_compare(path);
    if norm.contains(r"\appdata\local\temp\") || norm.contains(r"\windows\temp\") {
        return true;
    }
    if let Some(tmp) = temp_dir {
        let tmp_norm = normalize_path_for_compare(tmp);
        let tmp_prefix = tmp_norm.trim_end_matches('\\');
        if !tmp_prefix.is_empty()
            && norm.starts_with(tmp_prefix)
            && norm
                .as_bytes()
                .get(tmp_prefix.len())
                .is_some_and(|&b| b == b'\\')
        {
            return true;
        }
    }
    if let Some(parent) = path.parent() {
        for comp in parent.components() {
            let seg = comp.as_os_str().to_string_lossy().to_ascii_lowercase();
            if seg.ends_with(".zip")
                || seg.ends_with(".7z")
                || seg.ends_with(".rar")
                || seg.ends_with(".tar")
                || seg.ends_with(".gz")
                || seg.ends_with(".tgz")
                || seg.starts_with("rar$ex")
            {
                return true;
            }
        }
    }
    false
}

#[cfg(windows)]
pub(crate) fn validate_autostart_exe_path(exe_path: &Path, temp_dir: Option<&Path>) -> Result<()> {
    if is_temp_or_archive_exe_path(exe_path, temp_dir) {
        bail!(
            "Cannot enable Start with Windows while Airglow is running from a temporary or \
             unextracted archive folder ({}). Extract Airglow.exe to a permanent folder first.",
            exe_path.display()
        );
    }
    Ok(())
}

fn is_ephemeral_or_dev_exe_path(path: &Path, temp_dir: Option<&Path>) -> bool {
    let norm = normalize_path_for_compare(path);
    if norm.contains(r"\target\debug\") || norm.contains(r"\target\release\") {
        return true;
    }
    is_temp_or_archive_exe_path(path, temp_dir)
}

#[cfg(windows)]
fn is_legacy_airglow_1x_path(path: &Path) -> bool {
    let norm = normalize_path_for_compare(path);
    norm.contains(r"\appdata\local\airglow\current\")
        || norm.ends_with(r"\appdata\local\airglow\update.exe")
}

#[cfg(windows)]
fn is_downloads_path(path: &Path) -> bool {
    normalize_path_for_compare(path).contains(r"\downloads\")
}

#[cfg(windows)]
fn autostart_command_needs_refresh(existing_cmd: &str, current_exe: &Path) -> bool {
    let existing_exists = extract_exe_path_from_command(existing_cmd).is_some_and(|p| p.is_file());
    let temp_dir = std::env::temp_dir();
    autostart_command_needs_refresh_inner(existing_cmd, current_exe, existing_exists, Some(&temp_dir))
}

#[cfg(windows)]
fn autostart_command_needs_refresh_inner(
    existing_cmd: &str,
    current_exe: &Path,
    existing_exists: bool,
    temp_dir: Option<&Path>,
) -> bool {
    // Never automatically redirect autostart to an ephemeral (%TEMP%) or Cargo dev build.
    if is_ephemeral_or_dev_exe_path(current_exe, temp_dir) {
        return false;
    }
    let Some(existing_exe) = extract_exe_path_from_command(existing_cmd) else {
        return true;
    };
    if !existing_exists {
        return true;
    }
    let expected_exe = stabilize_scoop_path(current_exe);
    let existing_norm = normalize_path_for_compare(&existing_exe);
    let expected_norm = normalize_path_for_compare(&expected_exe);
    if existing_norm == expected_norm {
        return !contains_ascii_icase(existing_cmd, "--background");
    }
    // Upgrade versioned Scoop paths (`...\scoop\apps\airglow\<ver>\...`) to `current`.
    if normalize_path_for_compare(&stabilize_scoop_path(&existing_exe)) == expected_norm {
        return true;
    }
    // Upgrade legacy Airglow 1.x installs or a Downloads copy when launched from a permanent folder.
    if is_legacy_airglow_1x_path(&existing_exe) {
        return true;
    }
    if is_downloads_path(&existing_exe) && !is_downloads_path(current_exe) {
        return true;
    }
    // Existing entry still points to a valid installed executable: leave it untouched.
    false
}

/// Builds the startup command line for `exe_path`, rewriting Scoop versioned paths
/// (`...\scoop\apps\airglow\<ver>\...`) to `current` like Python Airglow's `autostart.py`.
pub fn autostart_command_for_exe(exe_path: &Path) -> String {
    let stable = stabilize_scoop_path(exe_path);
    format!("\"{}\" --background", stable.display())
}

fn stabilize_scoop_path(exe_path: &Path) -> PathBuf {
    let parts: Vec<std::ffi::OsString> = exe_path
        .components()
        .map(|c| c.as_os_str().to_os_string())
        .collect();
    let lower: Vec<String> = parts
        .iter()
        .map(|p| p.to_string_lossy().to_ascii_lowercase())
        .collect();
    for i in 0..lower.len().saturating_sub(3) {
        if lower[i] == "scoop" && lower[i + 1] == "apps" && lower[i + 2] == "airglow" {
            let mut out = PathBuf::new();
            for (idx, part) in parts.iter().enumerate() {
                if idx == i + 3 {
                    out.push("current");
                } else {
                    out.push(part);
                }
            }
            return out;
        }
    }
    exe_path.to_path_buf()
}

#[cfg(windows)]
fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
mod win_reg {
    use super::{WindowsDynamicLightingState, to_wide_null};
    use anyhow::{Result, bail};

    type HKey = isize;
    pub const HKEY_CURRENT_USER: HKey = 0x80000001u32 as i32 as isize;
    pub const HKEY_LOCAL_MACHINE: HKey = 0x80000002u32 as i32 as isize;
    const KEY_READ: u32 = 0x20019;
    const KEY_SET_VALUE: u32 = 0x0002;
    const REG_SZ: u32 = 1;
    const REG_EXPAND_SZ: u32 = 2;
    const REG_DWORD: u32 = 4;
    const REG_OPTION_NON_VOLATILE: u32 = 0;
    const ERROR_SUCCESS: i32 = 0;
    const ERROR_FILE_NOT_FOUND: i32 = 2;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn ExpandEnvironmentStringsW(lp_src: *const u16, lp_dst: *mut u16, n_size: u32) -> u32;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegCreateKeyExW(
            h_key: HKey,
            lp_sub_key: *const u16,
            reserved: u32,
            lp_class: *mut u16,
            dw_options: u32,
            sam_desired: u32,
            lp_security_attributes: *mut std::ffi::c_void,
            phk_result: *mut HKey,
            lpdw_disposition: *mut u32,
        ) -> i32;
        fn RegOpenKeyExW(
            h_key: HKey,
            lp_sub_key: *const u16,
            ul_options: u32,
            sam_desired: u32,
            phk_result: *mut HKey,
        ) -> i32;
        fn RegQueryValueExW(
            h_key: HKey,
            lp_value_name: *const u16,
            lp_reserved: *mut u32,
            lp_type: *mut u32,
            lp_data: *mut u8,
            lpcb_data: *mut u32,
        ) -> i32;
        fn RegSetValueExW(
            h_key: HKey,
            lp_value_name: *const u16,
            reserved: u32,
            dw_type: u32,
            lp_data: *const u8,
            cb_data: u32,
        ) -> i32;
        fn RegDeleteValueW(h_key: HKey, lp_value_name: *const u16) -> i32;
        fn RegCloseKey(h_key: HKey) -> i32;
    }

    /// Compile-time UTF-16 null-terminated encoding of ASCII `AUTOSTART_REG_SUBKEY`.
    const SUBKEY_WIDE: &[u16] = &[
        b'S' as u16, b'o' as u16, b'f' as u16, b't' as u16, b'w' as u16, b'a' as u16, b'r' as u16,
        b'e' as u16, b'\\' as u16, b'M' as u16, b'i' as u16, b'c' as u16, b'r' as u16, b'o' as u16,
        b's' as u16, b'o' as u16, b'f' as u16, b't' as u16, b'\\' as u16, b'W' as u16, b'i' as u16,
        b'n' as u16, b'd' as u16, b'o' as u16, b'w' as u16, b's' as u16, b'\\' as u16, b'C' as u16,
        b'u' as u16, b'r' as u16, b'r' as u16, b'e' as u16, b'n' as u16, b't' as u16, b'V' as u16,
        b'e' as u16, b'r' as u16, b's' as u16, b'i' as u16, b'o' as u16, b'n' as u16, b'\\' as u16,
        b'R' as u16, b'u' as u16, b'n' as u16, 0,
    ];
    /// Compile-time UTF-16 null-terminated encoding of `"Airglow"`.
    const AIRGLOW_VAL_WIDE: &[u16] = &[
        b'A' as u16, b'i' as u16, b'r' as u16, b'g' as u16, b'l' as u16, b'o' as u16, b'w' as u16,
        0,
    ];
    /// `Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run` in UTF-16.
    const STARTUP_APPROVED_SUBKEY_WIDE: &[u16] = &[
        b'S' as u16, b'o' as u16, b'f' as u16, b't' as u16, b'w' as u16, b'a' as u16, b'r' as u16,
        b'e' as u16, b'\\' as u16, b'M' as u16, b'i' as u16, b'c' as u16, b'r' as u16, b'o' as u16,
        b's' as u16, b'o' as u16, b'f' as u16, b't' as u16, b'\\' as u16, b'W' as u16, b'i' as u16,
        b'n' as u16, b'd' as u16, b'o' as u16, b'w' as u16, b's' as u16, b'\\' as u16, b'C' as u16,
        b'u' as u16, b'r' as u16, b'r' as u16, b'e' as u16, b'n' as u16, b't' as u16, b'V' as u16,
        b'e' as u16, b'r' as u16, b's' as u16, b'i' as u16, b'o' as u16, b'n' as u16, b'\\' as u16,
        b'E' as u16, b'x' as u16, b'p' as u16, b'l' as u16, b'o' as u16, b'r' as u16, b'e' as u16,
        b'r' as u16, b'\\' as u16, b'S' as u16, b't' as u16, b'a' as u16, b'r' as u16, b't' as u16,
        b'u' as u16, b'p' as u16, b'A' as u16, b'p' as u16, b'p' as u16, b'r' as u16, b'o' as u16,
        b'v' as u16, b'e' as u16, b'd' as u16, b'\\' as u16, b'R' as u16, b'u' as u16, b'n' as u16,
        0,
    ];

    /// `Software\Microsoft\Lighting` in UTF-16.
    const LIGHTING_SUBKEY_WIDE: &[u16] = &[
        b'S' as u16, b'o' as u16, b'f' as u16, b't' as u16, b'w' as u16, b'a' as u16, b'r' as u16,
        b'e' as u16, b'\\' as u16, b'M' as u16, b'i' as u16, b'c' as u16, b'r' as u16, b'o' as u16,
        b's' as u16, b'o' as u16, b'f' as u16, b't' as u16, b'\\' as u16, b'L' as u16, b'i' as u16,
        b'g' as u16, b'h' as u16, b't' as u16, b'i' as u16, b'n' as u16, b'g' as u16, 0,
    ];
    const AMBIENT_LIGHTING_ENABLED_WIDE: &[u16] = &[
        b'A' as u16, b'm' as u16, b'b' as u16, b'i' as u16, b'e' as u16, b'n' as u16, b't' as u16,
        b'L' as u16, b'i' as u16, b'g' as u16, b'h' as u16, b't' as u16, b'i' as u16, b'n' as u16,
        b'g' as u16, b'E' as u16, b'n' as u16, b'a' as u16, b'b' as u16, b'l' as u16, b'e' as u16,
        b'd' as u16, 0,
    ];
    const CONTROLLED_BY_FOREGROUND_WIDE: &[u16] = &[
        b'C' as u16, b'o' as u16, b'n' as u16, b't' as u16, b'r' as u16, b'o' as u16, b'l' as u16,
        b'l' as u16, b'e' as u16, b'd' as u16, b'B' as u16, b'y' as u16, b'F' as u16, b'o' as u16,
        b'r' as u16, b'e' as u16, b'g' as u16, b'r' as u16, b'o' as u16, b'u' as u16, b'n' as u16,
        b'd' as u16, 0,
    ];

    fn query_dword(hkey: HKey, value_wide: &[u16]) -> Option<u32> {
        let mut reg_type: u32 = 0;
        let mut val: u32 = 0;
        let mut size_bytes: u32 = std::mem::size_of::<u32>() as u32;
        let rc = unsafe {
            RegQueryValueExW(
                hkey,
                value_wide.as_ptr(),
                std::ptr::null_mut(),
                &mut reg_type,
                (&mut val as *mut u32).cast::<u8>(),
                &mut size_bytes,
            )
        };
        if rc == ERROR_SUCCESS && reg_type == REG_DWORD && size_bytes == 4 {
            Some(val)
        } else {
            None
        }
    }

    pub fn read_dynamic_lighting_state() -> WindowsDynamicLightingState {
        let mut hkey: HKey = 0;
        let rc = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                LIGHTING_SUBKEY_WIDE.as_ptr(),
                0,
                KEY_READ,
                &mut hkey,
            )
        };
        if rc != ERROR_SUCCESS {
            return WindowsDynamicLightingState::default();
        }
        let ambient = query_dword(hkey, AMBIENT_LIGHTING_ENABLED_WIDE) == Some(1);
        let fg = query_dword(hkey, CONTROLLED_BY_FOREGROUND_WIDE).unwrap_or(1) != 0;
        unsafe { RegCloseKey(hkey) };
        WindowsDynamicLightingState {
            ambient_lighting_enabled: ambient,
            controlled_by_foreground: fg,
        }
    }

    pub(crate) fn expand_env_strings_win32(raw: &str) -> String {
        if !raw.contains('%') {
            return raw.to_string();
        }
        let src = to_wide_null(raw);
        let needed = unsafe { ExpandEnvironmentStringsW(src.as_ptr(), std::ptr::null_mut(), 0) };
        if needed == 0 || needed > 32_768 {
            return raw.to_string();
        }
        let mut dst = vec![0u16; needed as usize];
        let written = unsafe { ExpandEnvironmentStringsW(src.as_ptr(), dst.as_mut_ptr(), needed) };
        if written == 0 || (written as usize) > dst.len() {
            return raw.to_string();
        }
        let mut slice = &dst[..written as usize];
        while slice.last() == Some(&0) {
            slice = &slice[..slice.len() - 1];
        }
        String::from_utf16_lossy(slice)
    }

    /// Checks whether Windows Task Manager / Startup Apps (`StartupApproved\Run\Airglow`) in `hive`
    /// has disabled Airglow. Returns `true` when enabled or when no `StartupApproved` entry exists.
    pub fn is_airglow_startup_approved_in(hive: HKey) -> bool {
        let mut hkey: HKey = 0;
        let rc = unsafe {
            RegOpenKeyExW(
                hive,
                STARTUP_APPROVED_SUBKEY_WIDE.as_ptr(),
                0,
                KEY_READ,
                &mut hkey,
            )
        };
        if rc != ERROR_SUCCESS {
            return true;
        }
        let mut reg_type: u32 = 0;
        let mut buf = [0u8; 32];
        let mut size_bytes: u32 = buf.len() as u32;
        let rc_val = unsafe {
            RegQueryValueExW(
                hkey,
                AIRGLOW_VAL_WIDE.as_ptr(),
                std::ptr::null_mut(),
                &mut reg_type,
                buf.as_mut_ptr(),
                &mut size_bytes,
            )
        };
        unsafe { RegCloseKey(hkey) };
        if rc_val != ERROR_SUCCESS || size_bytes == 0 {
            return true;
        }
        let n = (size_bytes as usize).min(buf.len());
        super::is_startup_approved_bytes_enabled(&buf[..n])
    }

    pub fn is_airglow_startup_approved() -> bool {
        is_airglow_startup_approved_in(HKEY_CURRENT_USER)
    }

    /// Removes any Task Manager disabled override in `StartupApproved\Run\Airglow` so re-enabling
    /// autostart in Airglow actually takes effect at next logon.
    pub fn clear_airglow_startup_disabled() {
        let mut hkey: HKey = 0;
        let rc = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                STARTUP_APPROVED_SUBKEY_WIDE.as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            )
        };
        if rc != ERROR_SUCCESS {
            return;
        }
        unsafe {
            let _ = RegDeleteValueW(hkey, AIRGLOW_VAL_WIDE.as_ptr());
            RegCloseKey(hkey);
        }
    }

    pub fn read_run_value_in(hive: HKey, value_name: &str) -> Option<String> {
        let name_wide;
        let name_ptr = if value_name == super::AUTOSTART_VALUE_NAME {
            AIRGLOW_VAL_WIDE.as_ptr()
        } else {
            name_wide = to_wide_null(value_name);
            name_wide.as_ptr()
        };
        let mut hkey: HKey = 0;
        let rc = unsafe {
            RegOpenKeyExW(
                hive,
                SUBKEY_WIDE.as_ptr(),
                0,
                KEY_READ,
                &mut hkey,
            )
        };
        if rc != ERROR_SUCCESS {
            return None;
        }
        let mut reg_type: u32 = 0;
        let mut size_bytes: u32 = 0;
        let rc_len = unsafe {
            RegQueryValueExW(
                hkey,
                name_ptr,
                std::ptr::null_mut(),
                &mut reg_type,
                std::ptr::null_mut(),
                &mut size_bytes,
            )
        };
        if rc_len != ERROR_SUCCESS
            || size_bytes < 2
            || (reg_type != REG_SZ && reg_type != REG_EXPAND_SZ)
        {
            unsafe { RegCloseKey(hkey) };
            return None;
        }
        let mut buf = vec![0u16; (size_bytes as usize).div_ceil(2)];
        let rc_val = unsafe {
            RegQueryValueExW(
                hkey,
                name_ptr,
                std::ptr::null_mut(),
                &mut reg_type,
                buf.as_mut_ptr() as *mut u8,
                &mut size_bytes,
            )
        };
        unsafe { RegCloseKey(hkey) };
        if rc_val != ERROR_SUCCESS || (reg_type != REG_SZ && reg_type != REG_EXPAND_SZ) {
            return None;
        }
        while buf.last() == Some(&0) {
            buf.pop();
        }
        let raw = String::from_utf16_lossy(&buf);
        if reg_type == REG_EXPAND_SZ {
            Some(expand_env_strings_win32(&raw))
        } else {
            Some(raw)
        }
    }

    pub fn read_run_value(value_name: &str) -> Option<String> {
        read_run_value_in(HKEY_CURRENT_USER, value_name)
    }

    pub fn set_run_value(value_name: &str, command: &str) -> Result<()> {
        let name_wide;
        let name_ptr = if value_name == super::AUTOSTART_VALUE_NAME {
            AIRGLOW_VAL_WIDE.as_ptr()
        } else {
            name_wide = to_wide_null(value_name);
            name_wide.as_ptr()
        };
        let wide_cmd = to_wide_null(command);
        let mut hkey: HKey = 0;
        let rc = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                SUBKEY_WIDE.as_ptr(),
                0,
                std::ptr::null_mut(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                std::ptr::null_mut(),
                &mut hkey,
                std::ptr::null_mut(),
            )
        };
        if rc != ERROR_SUCCESS {
            bail!("Could not open or create HKCU Run registry key (Win32 error {rc})");
        }
        let rc_set = unsafe {
            RegSetValueExW(
                hkey,
                name_ptr,
                0,
                REG_SZ,
                wide_cmd.as_ptr() as *const u8,
                (wide_cmd.len() * 2) as u32,
            )
        };
        unsafe { RegCloseKey(hkey) };
        if rc_set != ERROR_SUCCESS {
            bail!("Could not write autostart registry value (Win32 error {rc_set})");
        }
        Ok(())
    }

    pub fn delete_run_value(value_name: &str) -> Result<()> {
        let name_wide;
        let name_ptr = if value_name == super::AUTOSTART_VALUE_NAME {
            AIRGLOW_VAL_WIDE.as_ptr()
        } else {
            name_wide = to_wide_null(value_name);
            name_wide.as_ptr()
        };
        let mut hkey: HKey = 0;
        let rc = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                SUBKEY_WIDE.as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            )
        };
        if !should_proceed_delete_open_rc(rc)? {
            return Ok(());
        }
        let rc_del = unsafe { RegDeleteValueW(hkey, name_ptr) };
        unsafe { RegCloseKey(hkey) };
        if rc_del != ERROR_SUCCESS && rc_del != ERROR_FILE_NOT_FOUND {
            bail!("Could not delete autostart registry value (Win32 error {rc_del})");
        }
        Ok(())
    }

    pub(crate) fn should_proceed_delete_open_rc(rc: i32) -> Result<bool> {
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        if rc != ERROR_SUCCESS {
            bail!("Could not open HKCU Run registry key (Win32 error {rc})");
        }
        Ok(true)
    }
}

#[cfg(target_os = "linux")]
pub(crate) use linux_desktop::desktop_config_base;

/// Per-user freedesktop autostart. The application owns only its exact
/// generated entry. Explicit edits or unrelated files at that path survive.
#[cfg(target_os = "linux")]
mod linux_desktop {
    use anyhow::{Context, Result, bail};
    use std::fs;
    use std::io::{ErrorKind, Read, Write};
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
    use std::path::{Component, Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicU64, Ordering};

    const LAUNCHER: &str = "/usr/bin/airglow";
    const BUNDLED_EXE: &str = "/opt/airglow/airglow-ui";
    const MAX_ENTRY: u64 = 16 * 1024;

    #[derive(Debug, PartialEq, Eq)]
    pub(super) struct Entry {
        path: PathBuf,
        pub(super) command: String,
        disabled: bool,
    }

    impl Entry {
        pub(super) fn enabled(&self) -> bool {
            !self.disabled && executable(&self.path)
        }
    }

    fn executable(path: &Path) -> bool {
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }

    fn launcher(exe: &Path) -> &Path {
        if exe == Path::new(BUNDLED_EXE) && executable(Path::new(LAUNCHER)) {
            Path::new(LAUNCHER)
        } else {
            exe
        }
    }

    fn absolute_path(path: &Path) -> bool {
        path.is_absolute()
            && path.parent().is_some()
            && !path.components().any(|c| matches!(c, Component::ParentDir))
    }

    pub(super) fn permanent(exe: &Path) -> bool {
        absolute_path(exe)
            && !["/tmp", "/var/tmp", "/run/user"]
                .iter()
                .any(|p| exe.starts_with(p))
            && !super::is_ephemeral_or_dev_exe_path(exe, Some(&std::env::temp_dir()))
    }

    /// Resolve only the desktop user's XDG configuration root. Never follow
    /// links within autostart or Airglow's private bridge profile.
    pub(crate) fn desktop_config_base(home: &Path) -> std::io::Result<PathBuf> {
        use std::io::Error;
        if !absolute_path(home) {
            return Err(Error::other("A user configuration directory is required."));
        }
        let link = match fs::symlink_metadata(home) {
            Ok(meta) if meta.is_symlink() => meta,
            Ok(_) => return Ok(home.to_owned()),
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(home.to_owned()),
            Err(e) => return Err(e),
        };
        // SAFETY: geteuid has no preconditions or failure case.
        let uid = unsafe { libc::geteuid() };
        let parent = home
            .parent()
            .ok_or_else(|| Error::other("Missing config parent"))?;
        let target = parent.join(fs::read_link(home)?);
        if link.uid() != uid || !absolute_path(&target) {
            return Err(Error::other("Untrusted configuration link."));
        }
        // Inspect both paths, including the resolved directory. A sticky
        // ancestor such as /tmp may contain a private directory, but the
        // selected configuration directory itself must be user-controlled.
        for dir in parent.ancestors().chain(target.ancestors()) {
            let meta = fs::symlink_metadata(dir)?;
            let shared = meta.mode() & 0o022 != 0;
            if !meta.is_dir()
                || (meta.uid() != 0 && meta.uid() != uid)
                || (shared && meta.mode() & 0o1000 == 0)
                || (dir == target && (shared || meta.uid() != uid))
            {
                return Err(Error::other("Unsafe linked configuration directory."));
            }
        }
        Ok(target)
    }

    fn entry_path(home: &Path) -> Result<PathBuf> {
        let home = desktop_config_base(home)?;
        let directory = home.join("autostart");
        for parent in [home.as_path(), directory.as_path()] {
            match fs::symlink_metadata(parent) {
                Ok(metadata) if !metadata.is_dir() => {
                    bail!(
                        "Autostart requires a regular directory at {}",
                        parent.display()
                    );
                }
                Ok(_) => {}
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(directory.join("airglow.desktop"))
    }

    // Desktop Entry §7 applies string unescaping before Exec unquoting.
    // Escape the executable as one argument; never construct a shell command.
    fn contents(exe: &Path) -> Result<String> {
        let path = exe
            .to_str()
            .context("Autostart requires a UTF-8 executable path")?;
        if !absolute_path(exe) || path.contains('=') || path.chars().any(char::is_control) {
            bail!("The executable path cannot be used in a desktop entry.");
        }
        let mut quoted = String::new();
        for ch in path.chars() {
            match ch {
                '%' => quoted.push_str("%%"),
                '\\' => quoted.push_str(r"\\\\"),
                '"' | '$' | '`' => {
                    quoted.push_str(r"\\");
                    quoted.push(ch);
                }
                _ => quoted.push(ch),
            }
        }
        let try_exec = path.replace('\\', r"\\");
        Ok(format!(
            "[Desktop Entry]\nType=Application\nName=Airglow\nIcon=io.github.Heavenlystorm.Airglow\n\
             Terminal=false\nX-Airglow-Managed=true\nTryExec={try_exec}\n\
             Exec=\"{quoted}\" --background\n"
        ))
    }

    fn parse(text: &str) -> Result<Entry> {
        let mut cleaned = String::with_capacity(text.len());
        let mut disabled = false;
        for line in text.lines() {
            match line {
                "Hidden=true" | "X-GNOME-Autostart-enabled=false" => disabled = true,
                "Hidden=false" | "X-GNOME-Autostart-enabled=true" => {}
                _ => {
                    cleaned.push_str(line);
                    cleaned.push('\n');
                }
            }
        }
        let value = |key| cleaned.lines().find_map(|line| line.strip_prefix(key));
        let path = PathBuf::from(
            value("TryExec=")
                .context("Missing Airglow launcher")?
                .replace(r"\\", "\\"),
        );
        if cleaned != contents(&path)? {
            bail!("Autostart entry is not managed by Airglow.");
        }
        Ok(Entry {
            path,
            command: value("Exec=")
                .context("Missing Airglow command")?
                .to_owned(),
            disabled,
        })
    }

    fn read(path: &Path) -> Result<Option<Entry>> {
        let metadata = match fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if !metadata.is_file() || metadata.nlink() != 1 || metadata.len() > MAX_ENTRY {
            bail!(
                "Refusing linked or invalid autostart entry at {}",
                path.display()
            );
        }
        // A replacement symlink or FIFO must neither redirect the reader nor
        // block startup between the metadata check and opening the file.
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        let opened = file.metadata()?;
        if !opened.is_file()
            || opened.nlink() != 1
            || (opened.dev(), opened.ino()) != (metadata.dev(), metadata.ino())
        {
            bail!("Autostart entry changed during inspection.");
        }
        let mut text = String::new();
        file.take(MAX_ENTRY + 1).read_to_string(&mut text)?;
        if text.len() as u64 > MAX_ENTRY {
            bail!("Autostart entry exceeds the size limit.");
        }
        parse(&text).map(Some).with_context(|| {
            format!(
                "Leaving an existing or customized file untouched at {}",
                path.display()
            )
        })
    }

    pub(super) fn current(home: &Path) -> Option<Entry> {
        read(&entry_path(home).ok()?).ok().flatten()
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    pub(super) enum Action {
        Enable,
        Disable,
        Refresh,
    }

    pub(super) fn update(home: &Path, exe: &Path, action: Action) -> Result<bool> {
        let path = entry_path(home)?;
        let previous = read(&path)?;
        if action == Action::Disable {
            if previous.is_none() {
                return Ok(false);
            }
            fs::remove_file(&path).context("Remove Airglow sign-in entry")?;
            return Ok(true);
        }
        if action == Action::Refresh
            && previous
                .as_ref()
                .is_none_or(|entry| entry.disabled || entry.enabled())
        {
            return Ok(false);
        }
        let target = launcher(exe);
        if !executable(target) {
            bail!("Airglow cannot start from {}", target.display());
        }
        if previous
            .as_ref()
            .is_some_and(|entry| !entry.disabled && entry.path == target)
        {
            return Ok(false);
        }
        let content = contents(target)?;
        let dir = path.parent().context("Missing autostart directory")?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let tmp = dir.join(format!(
            ".airglow-{}-{}.tmp",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let mut out = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        let result = (|| -> Result<()> {
            out.write_all(content.as_bytes())?;
            out.sync_all()?;
            if previous.is_none() {
                // Atomic create-if-absent, including when a second writer won
                // the race between discovery and the initial sign-in toggle.
                fs::hard_link(&tmp, &path)?;
            } else {
                if read(&path)? != previous {
                    bail!("Autostart entry changed during update.");
                }
                fs::rename(&tmp, &path)?;
            }
            Ok(())
        })();
        let _ = fs::remove_file(&tmp);
        result.context("Save Airglow sign-in entry")?;
        Ok(true)
    }

    fn open_command(target: &std::ffi::OsStr, system_installed: bool) -> Command {
        let opener = if system_installed {
            "/usr/bin/xdg-open"
        } else {
            "/opt/airglow/libexec/xdg-open"
        };
        let mut cmd = Command::new(opener);
        cmd.arg(target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        cmd
    }

    pub(super) fn open(target: &std::ffi::OsStr) -> Result<()> {
        let mut child = open_command(target, executable(Path::new("/usr/bin/xdg-open")))
            .spawn()
            .context("Start the desktop link and folder opener")?;
        // Some desktop handlers stay alive until their window closes. Reap
        // them away from fan control and the render loop.
        std::thread::Builder::new()
            .name("airglow-xdg-open".into())
            .spawn(move || {
                let _ = child.wait();
            })?;
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::ffi::OsStr;
        use std::os::unix::fs::symlink;

        // Only this disposable directory is used for desktop entry tests.
        // No real config lookup, application launch, or login change.
        struct Scratch(PathBuf);

        impl Scratch {
            fn new() -> Self {
                let timestamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos();
                let path = std::env::temp_dir()
                    .join(format!("airglow-xdg-{}-{timestamp}", std::process::id()));
                fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
                Self(path)
            }

            fn fake_exe(&self, name: &str) -> PathBuf {
                let file = self.0.join(name);
                fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o700)
                    .open(&file)
                    .unwrap();
                file
            }
        }

        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        #[test]
        fn sign_in_entry_uses_one_escaped_executable_and_rejects_bad_paths() {
            let path = Path::new("/opt/München path/\"test\"$HOME\\x%U");
            let text = contents(path).unwrap();
            let entry = parse(&text).unwrap();
            assert_eq!(entry.path, path);
            assert_eq!(
                entry.command,
                r#""/opt/München path/\\"test\\"\\$HOME\\\\x%%U" --background"#
            );
            for bad in [
                "relative",
                "/opt/../tool",
                "/opt/x=y",
                "/opt/a\nExec=bad",
                "/",
            ] {
                assert!(contents(Path::new(bad)).is_err());
            }
            assert!(!permanent(Path::new("/tmp/airglow")));
            assert!(!permanent(Path::new("/home/test/target/debug/airglow-ui")));
            assert!(entry_path(Path::new("relative-home")).is_err());
        }

        #[test]
        fn startup_toggle_is_idempotent_and_preserves_a_disabled_or_working_install() {
            let scratch = Scratch::new();
            let home = scratch.0.join("config");
            let exe = scratch.fake_exe("Airglow Stable");
            let moved = scratch.fake_exe("Airglow New");
            let path = entry_path(&home).unwrap();
            assert!(!update(&home, &exe, Action::Refresh).unwrap());
            assert!(!update(&home, &exe, Action::Disable).unwrap());
            assert!(!home.exists());
            assert!(update(&home, &exe, Action::Enable).unwrap());
            assert!(current(&home).unwrap().enabled());
            assert!(!update(&home, &exe, Action::Enable).unwrap());
            assert!(!update(&home, &moved, Action::Refresh).unwrap());
            assert_eq!(current(&home).unwrap().path, exe);
            fs::remove_file(&exe).unwrap();
            assert!(!current(&home).unwrap().enabled());
            for flag in ["Hidden=true", "X-GNOME-Autostart-enabled=false"] {
                let text = format!("{}{flag}\n", contents(&exe).unwrap());
                fs::write(&path, &text).unwrap();
                assert!(!current(&home).unwrap().enabled());
                assert!(!update(&home, &moved, Action::Refresh).unwrap());
                assert_eq!(fs::read_to_string(&path).unwrap(), text);
            }
            fs::write(&path, contents(&exe).unwrap()).unwrap();
            assert!(update(&home, &moved, Action::Refresh).unwrap());
            assert_eq!(current(&home).unwrap().path, moved);
            assert!(current(&home).unwrap().enabled());
            assert!(update(&home, &moved, Action::Disable).unwrap());
            assert!(!path.exists());
        }

        #[test]
        fn linked_xdg_base_allows_startup_without_following_autostart_links() {
            let scratch = Scratch::new();
            let base = scratch.0.join("private");
            let home = scratch.0.join("config");
            let exe = scratch.fake_exe("Airglow");
            fs::DirBuilder::new().mode(0o700).create(&base).unwrap();
            symlink(&base, &home).unwrap();
            assert!(update(&home, &exe, Action::Enable).unwrap());
            assert!(current(&home).unwrap().enabled());
            let dir = base.canonicalize().unwrap().join("autostart");
            let path = dir.join("airglow.desktop");
            assert_eq!(entry_path(&home).unwrap(), path);
            assert!(path.is_file());
            assert!(update(&home, &exe, Action::Disable).unwrap());
            assert!(!path.exists());
            symlink(&exe, &path).unwrap();
            assert!(update(&home, &exe, Action::Disable).is_err());
            assert!(path.is_symlink());
            fs::remove_file(&path).unwrap();
            fs::remove_dir(&dir).unwrap();
            symlink(&scratch.0, &dir).unwrap();
            assert!(update(&home, &exe, Action::Enable).is_err());
            assert!(!scratch.0.join("airglow.desktop").exists());
        }

        #[test]
        fn linked_xdg_base_rejects_broken_shared_and_traversing_paths() {
            let scratch = Scratch::new();
            let base = scratch.0.join("shared");
            let home = scratch.0.join("config");
            let exe = scratch.fake_exe("Airglow");
            symlink(&base, &home).unwrap();
            assert!(update(&home, &exe, Action::Enable).is_err());
            assert!(!base.exists());
            fs::create_dir(&base).unwrap();
            fs::set_permissions(&base, fs::Permissions::from_mode(0o777)).unwrap();
            assert!(update(&home, &exe, Action::Enable).is_err());
            fs::set_permissions(&base, fs::Permissions::from_mode(0o700)).unwrap();
            assert!(update(&base.join("../config"), &exe, Action::Enable).is_err());
            let chain = scratch.0.join("chain");
            symlink(&home, &chain).unwrap();
            assert!(update(&chain, &exe, Action::Enable).is_err());
            let indirect = scratch.0.join("indirect");
            symlink("shared/../shared", &indirect).unwrap();
            assert!(update(&indirect, &exe, Action::Enable).is_err());
            assert!(!base.join("autostart").exists());
        }

        #[test]
        fn startup_rejects_foreign_modified_and_linked_entries_without_clobbering() {
            let scratch = Scratch::new();
            let exe = scratch.fake_exe("Airglow");
            let home = scratch.0.join("config");
            let path = entry_path(&home).unwrap();
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let expect_refusal = || {
                for action in [Action::Enable, Action::Disable, Action::Refresh] {
                    assert!(update(&home, &exe, action).is_err());
                }
            };
            for text in [
                "[Desktop Entry]\nName=Other\nExec=/usr/bin/other\n".to_string(),
                format!("{}OnlyShowIn=Other;\n", contents(&exe).unwrap()),
            ] {
                fs::write(&path, &text).unwrap();
                expect_refusal();
                assert_eq!(fs::read_to_string(&path).unwrap(), text);
            }
            fs::remove_file(&path).unwrap();
            let protected = scratch.0.join("protected");
            let original = contents(&exe).unwrap();
            fs::write(&protected, &original).unwrap();
            symlink(&protected, &path).unwrap();
            expect_refusal();
            fs::remove_file(&path).unwrap();
            fs::hard_link(&protected, &path).unwrap();
            expect_refusal();
            fs::remove_file(&path).unwrap();
            fs::remove_dir(path.parent().unwrap()).unwrap();
            symlink(&scratch.0, path.parent().unwrap()).unwrap();
            expect_refusal();
            assert_eq!(fs::read_to_string(&protected).unwrap(), original);
        }

        #[test]
        fn xdg_open_receives_one_literal_argument_without_launching_anything() {
            for target in [
                "/home/user/airglow & files",
                "https://example.test/a?b=$HOME&c='x'",
            ] {
                for (installed, expected) in [
                    (true, "/usr/bin/xdg-open"),
                    (false, "/opt/airglow/libexec/xdg-open"),
                ] {
                    let command = open_command(OsStr::new(target), installed);
                    assert_eq!(command.get_program(), OsStr::new(expected));
                    assert_eq!(
                        command.get_args().collect::<Vec<_>>(),
                        vec![OsStr::new(target)]
                    );
                }
            }
        }
    }
}

/// Returns the current user's sign-in command when configured.
pub fn current_autostart_command() -> Option<String> {
    #[cfg(windows)]
    {
        win_reg::read_run_value(AUTOSTART_VALUE_NAME)
    }
    #[cfg(target_os = "linux")]
    {
        linux_desktop::current(&crate::config::linux_config_home()).map(|entry| entry.command)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        None
    }
}

#[cfg(any(windows, test))]
pub(crate) fn resolve_autostart_enabled<F>(
    hkcu_cmd: Option<&str>,
    hkcu_approved: bool,
    hklm_cmd: Option<&str>,
    hklm_approved: bool,
    is_file: F,
) -> bool
where
    F: Fn(&Path) -> bool,
{
    if let Some(cmd) = hkcu_cmd {
        if !hkcu_approved {
            return false;
        }
        if extract_exe_path_from_command(cmd).is_some_and(|p| is_file(&p)) {
            return true;
        }
    }
    if let Some(cmd) = hklm_cmd {
        return hkcu_approved
            && hklm_approved
            && extract_exe_path_from_command(cmd).is_some_and(|p| is_file(&p));
    }
    false
}

/// Check the Windows Run registration or the user's Linux desktop entry.
/// A disabled or missing executable does not count as enabled.
pub fn is_autostart_enabled() -> bool {
    #[cfg(windows)]
    {
        let hkcu_cmd = win_reg::read_run_value_in(win_reg::HKEY_CURRENT_USER, AUTOSTART_VALUE_NAME);
        let hkcu_approved = win_reg::is_airglow_startup_approved_in(win_reg::HKEY_CURRENT_USER);
        if hkcu_cmd.is_some() && !hkcu_approved {
            return false;
        }
        if let Some(ref cmd) = hkcu_cmd
            && extract_exe_path_from_command(cmd).is_some_and(|p| p.is_file())
        {
            return true;
        }
        let hklm_cmd =
            win_reg::read_run_value_in(win_reg::HKEY_LOCAL_MACHINE, AUTOSTART_VALUE_NAME);
        let hklm_approved = if hklm_cmd.is_some() {
            win_reg::is_airglow_startup_approved_in(win_reg::HKEY_LOCAL_MACHINE)
        } else {
            true
        };
        resolve_autostart_enabled(
            hkcu_cmd.as_deref(),
            hkcu_approved,
            hklm_cmd.as_deref(),
            hklm_approved,
            |p| p.is_file(),
        )
    }
    #[cfg(target_os = "linux")]
    {
        linux_desktop::current(&crate::config::linux_config_home()).is_some_and(|entry| entry.enabled())
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        false
    }
}

/// Repair an existing stale sign-in command. Never opt a user into autostart
/// or override a startup entry disabled in desktop settings.
pub fn refresh_autostart_if_stale() -> Result<bool> {
    let exe = std::env::current_exe().context("resolve current executable path")?;
    refresh_autostart_if_stale_for_exe(&exe)
}

/// Same as [`refresh_autostart_if_stale`] for an explicit executable path.
pub fn refresh_autostart_if_stale_for_exe(exe_path: &Path) -> Result<bool> {
    #[cfg(windows)]
    {
        let Some(existing) = win_reg::read_run_value(AUTOSTART_VALUE_NAME) else {
            return Ok(false);
        };
        if !win_reg::is_airglow_startup_approved() {
            return Ok(false);
        }
        if !autostart_command_needs_refresh(&existing, exe_path) {
            return Ok(false);
        }
        let cmd = autostart_command_for_exe(exe_path);
        win_reg::set_run_value(AUTOSTART_VALUE_NAME, &cmd)?;
        Ok(true)
    }
    #[cfg(target_os = "linux")]
    {
        if !linux_desktop::permanent(exe_path) {
            return Ok(false);
        }
        linux_desktop::update(
            &crate::config::linux_config_home(),
            exe_path,
            linux_desktop::Action::Refresh,
        )
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = exe_path;
        Ok(false)
    }
}

/// Enable or disable automatic startup at sign-in for the current executable.
pub fn set_autostart(enabled: bool) -> Result<()> {
    let exe = std::env::current_exe().context("resolve current executable path")?;
    set_autostart_for_exe(enabled, &exe)
}

/// Enable or disable automatic startup at sign-in for an explicit executable path.
pub fn set_autostart_for_exe(enabled: bool, exe_path: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        if enabled {
            validate_autostart_exe_path(exe_path, Some(&std::env::temp_dir()))?;
            let cmd = autostart_command_for_exe(exe_path);
            win_reg::set_run_value(AUTOSTART_VALUE_NAME, &cmd)?;
            win_reg::clear_airglow_startup_disabled();
            Ok(())
        } else {
            win_reg::delete_run_value(AUTOSTART_VALUE_NAME)
        }
    }
    #[cfg(target_os = "linux")]
    {
        use linux_desktop::Action;
        if enabled && !linux_desktop::permanent(exe_path) {
            bail!("Install Airglow in a permanent folder before enabling startup at sign-in.");
        }
        let action = if enabled { Action::Enable } else { Action::Disable };
        linux_desktop::update(&crate::config::linux_config_home(), exe_path, action).map(|_| ())
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (enabled, exe_path);
        bail!("Automatic startup is unavailable on this platform")
    }
}

// ------------------------------------------------------------------ Diagnostics report export

fn collect_env_secrets() -> Vec<String> {
    let mut set = BTreeSet::new();
    for key in [
        "USERNAME",
        "COMPUTERNAME",
        "USERDOMAIN",
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "ONEDRIVE",
        #[cfg(target_os = "linux")]
        "HOME",
        #[cfg(target_os = "linux")]
        "USER",
        #[cfg(target_os = "linux")]
        "LOGNAME",
        #[cfg(target_os = "linux")]
        "HOSTNAME",
        #[cfg(target_os = "linux")]
        "XDG_CONFIG_HOME",
        #[cfg(target_os = "linux")]
        "XDG_CACHE_HOME",
    ] {
        let min_len = if matches!(key, "USERNAME" | "USER" | "LOGNAME") { 2 } else { 3 };
        if let Ok(val) = std::env::var(key)
            && val.len() >= min_len
        {
            set.insert(val.clone());
            set.insert(val.replace('\\', "/"));
            set.insert(val.replace('\\', "\\\\"));
        }
    }
    let mut list: Vec<String> = set.into_iter().filter(|s| s.len() >= 2).collect();
    // Longest first so full paths are redacted before bare usernames.
    list.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    list
}

#[inline]
fn is_word_boundary_blocker(c: char, short_token: bool) -> bool {
    c.is_alphanumeric() || (short_token && c == '_')
}

fn check_unicode_word_boundaries(text: &str, start: usize, end: usize, short_token: bool) -> bool {
    let before_ok = text[..start]
        .chars()
        .next_back()
        .is_none_or(|c| !is_word_boundary_blocker(c, short_token));
    let after_ok = text[end..]
        .chars()
        .next()
        .is_none_or(|c| !is_word_boundary_blocker(c, short_token));
    before_ok && after_ok
}

fn replace_unicode_case_insensitive(
    text: &str,
    needle: &str,
    replacement: &str,
    require_word_boundaries: bool,
    short_token: bool,
) -> Option<String> {
    let needle_lower = needle.to_lowercase();
    if needle_lower.is_empty() {
        return None;
    }
    let mut hay_lower = String::with_capacity(text.len());
    let mut boundaries: Vec<(usize, usize)> = Vec::with_capacity(text.len() + 1);
    for (orig_idx, ch) in text.char_indices() {
        boundaries.push((hay_lower.len(), orig_idx));
        for lc in ch.to_lowercase() {
            hay_lower.push(lc);
        }
    }
    boundaries.push((hay_lower.len(), text.len()));

    let first = hay_lower.find(&needle_lower)?;
    let mut out = String::with_capacity(text.len());
    let mut orig_pos = 0usize;
    let mut next_match = Some(first);
    let mut replaced_any = false;

    while let Some(lower_abs) = next_match {
        let lower_end = lower_abs + needle_lower.len();
        let mapped = match (
            boundaries.binary_search_by_key(&lower_abs, |&(l, _)| l),
            boundaries.binary_search_by_key(&lower_end, |&(l, _)| l),
        ) {
            (Ok(si), Ok(ei)) => Some((boundaries[si].1, boundaries[ei].1)),
            _ => None,
        };
        if let Some((orig_abs, orig_end)) = mapped
            && orig_abs >= orig_pos
            && (!require_word_boundaries
                || check_unicode_word_boundaries(text, orig_abs, orig_end, short_token))
        {
            out.push_str(&text[orig_pos..orig_abs]);
            out.push_str(replacement);
            orig_pos = orig_end;
            replaced_any = true;
            next_match = hay_lower[lower_end..]
                .find(&needle_lower)
                .map(|rel| lower_end + rel);
        } else {
            let step = hay_lower[lower_abs..]
                .chars()
                .next()
                .map_or(1, char::len_utf8);
            let search_from = lower_abs + step;
            next_match = hay_lower[search_from..]
                .find(&needle_lower)
                .map(|rel| search_from + rel);
        }
    }
    if !replaced_any {
        return None;
    }
    out.push_str(&text[orig_pos..]);
    Some(out)
}

fn replace_ascii_case_insensitive_in_place(
    text: &mut String,
    hay_lower: &mut String,
    needle: &str,
    replacement: &str,
    require_word_boundaries: bool,
) {
    if needle.is_empty() {
        return;
    }
    let short_token = require_word_boundaries && needle.chars().count() <= 2;
    if !needle.is_ascii() {
        if let Some(updated) = replace_unicode_case_insensitive(
            text,
            needle,
            replacement,
            require_word_boundaries,
            short_token,
        ) {
            *text = updated;
            *hay_lower = text.to_ascii_lowercase();
        }
        return;
    }
    if hay_lower.len() != text.len() {
        *hay_lower = text.to_ascii_lowercase();
    }
    let needle_lower = needle.to_ascii_lowercase();
    let Some(first) = hay_lower.find(&needle_lower) else {
        return;
    };
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    let mut next_match = Some(first);
    let mut replaced_any = false;
    while let Some(abs) = next_match {
        let end = abs + needle_lower.len();
        let boundary_ok = !require_word_boundaries
            || check_unicode_word_boundaries(text, abs, end, short_token);
        if boundary_ok {
            out.push_str(&text[pos..abs]);
            out.push_str(replacement);
            pos = end;
            replaced_any = true;
            next_match = hay_lower[pos..].find(&needle_lower).map(|rel| pos + rel);
        } else {
            let step = hay_lower[abs..].chars().next().map_or(1, char::len_utf8);
            let search_from = abs + step;
            next_match = hay_lower[search_from..]
                .find(&needle_lower)
                .map(|rel| search_from + rel);
        }
    }
    if !replaced_any {
        return;
    }
    out.push_str(&text[pos..]);
    *text = out;
    *hay_lower = text.to_ascii_lowercase();
}

/// Redacts `http(s)://user:pass@host` URL userinfo credentials to `http(s)://<redacted>@host`.
fn scrub_url_userinfo(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut pos = 0usize;
    let mut changed = false;

    while pos < text.len() {
        let rem = &lower[pos..];
        let next_http = rem.find("http://");
        let next_https = rem.find("https://");
        let (rel, scheme_len) = match (next_http, next_https) {
            (Some(a), Some(b)) => {
                if a <= b {
                    (a, "http://".len())
                } else {
                    (b, "https://".len())
                }
            }
            (Some(a), None) => (a, "http://".len()),
            (None, Some(b)) => (b, "https://".len()),
            (None, None) => break,
        };
        let scheme_start = pos + rel;
        let auth_start = scheme_start + scheme_len;
        let after_scheme = &text[auth_start..];
        if let Some(rest_after_redacted) = after_scheme.strip_prefix("<redacted>@") {
            let skip_to = text.len() - rest_after_redacted.len();
            out.push_str(&text[pos..skip_to]);
            pos = skip_to;
            continue;
        }
        let auth_len = after_scheme
            .find(|c: char| {
                matches!(c, '/' | '?' | '#' | '"' | '\'' | '<' | '>')
                    || c.is_whitespace()
                    || c.is_control()
            })
            .unwrap_or(after_scheme.len());
        let authority = &after_scheme[..auth_len];
        if let Some(at_rel) = authority.rfind('@') {
            let userinfo = &authority[..at_rel];
            let host = &authority[at_rel + 1..];
            if !userinfo.is_empty() && !host.is_empty() {
                out.push_str(&text[pos..auth_start]);
                out.push_str("<redacted>@");
                pos = auth_start + at_rel + 1;
                changed = true;
                continue;
            }
        }
        out.push_str(&text[pos..auth_start]);
        pos = auth_start;
    }

    if !changed {
        return text.to_string();
    }
    out.push_str(&text[pos..]);
    out
}

/// Deterministic 64-bit FNV-1a short hex digest (8 hex chars) for anonymizing OpenRGB serials
/// while keeping device IDs correlated across sections of a diagnostics report.
fn short_serial_hash(serial: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in serial.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("s{:08x}", (hash as u32) ^ ((hash >> 32) as u32))
}

/// Replaces the serial segment of `openrgb:<slug>:<serial>` with a stable short hash.
fn scrub_openrgb_serials(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(idx) = rest.find("openrgb:") {
        out.push_str(&rest[..idx]);
        let after_prefix = &rest[idx + "openrgb:".len()..];
        let slug_len = after_prefix
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-')
            .count();
        if slug_len > 0 && after_prefix.as_bytes().get(slug_len) == Some(&b':') {
            let after_slug = &after_prefix[slug_len + 1..];
            let serial_len = after_slug
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-')
                .count();
            if serial_len > 0 {
                let slug = &after_prefix[..slug_len];
                let serial = &after_slug[..serial_len];
                out.push_str("openrgb:");
                out.push_str(slug);
                out.push(':');
                out.push_str(&short_serial_hash(serial));
                rest = &after_slug[serial_len..];
                continue;
            }
        }
        out.push_str("openrgb:");
        rest = after_prefix;
    }
    out.push_str(rest);
    out
}

/// Scrubs user/PC environment strings and OpenRGB serial numbers from diagnostics text.
pub fn scrub_diagnostics_text(text: &str) -> String {
    let secrets = collect_env_secrets();
    scrub_diagnostics_with_secrets(text, &secrets)
}

/// Scrubs explicit secret strings (longest-first recommended), URL userinfo credentials,
/// and OpenRGB serial numbers.
pub fn scrub_diagnostics_with_secrets(text: &str, secrets: &[String]) -> String {
    let mut cleaned = scrub_url_userinfo(text);
    let mut ordered: Vec<&String> = secrets.iter().filter(|s| s.len() >= 2).collect();
    ordered.sort_by_key(|s| std::cmp::Reverse(s.len()));
    let mut hay_lower = cleaned.to_ascii_lowercase();
    for secret in ordered {
        let is_bare_token = !secret.contains('\\') && !secret.contains('/');
        replace_ascii_case_insensitive_in_place(
            &mut cleaned,
            &mut hay_lower,
            secret,
            "<redacted>",
            is_bare_token,
        );
    }
    scrub_openrgb_serials(&cleaned)
}

/// Recursively scrubs `Value::String` leaves and dynamic `Value::Object` map keys (whenever a key
/// changes under scrubbing) across a JSON document, guaranteeing that JSON structure, booleans
/// (`true`/`false`), `null`, and numbers are never corrupted.
pub fn scrub_diagnostics_json_with_secrets(value: &mut Value, secrets: &[String]) {
    match value {
        Value::String(s) => {
            *s = scrub_diagnostics_with_secrets(s, secrets);
        }
        Value::Array(items) => {
            for item in items {
                scrub_diagnostics_json_with_secrets(item, secrets);
            }
        }
        Value::Object(map) => {
            for val in map.values_mut() {
                scrub_diagnostics_json_with_secrets(val, secrets);
            }
            let any_key_changed = map
                .keys()
                .any(|k| scrub_diagnostics_with_secrets(k, secrets) != *k);
            if any_key_changed {
                let old = std::mem::take(map);
                let mut rebuilt = serde_json::Map::with_capacity(old.len());
                for (k, v) in old {
                    let scrubbed_k = scrub_diagnostics_with_secrets(&k, secrets);
                    let final_k = if !rebuilt.contains_key(&scrubbed_k) {
                        scrubbed_k
                    } else {
                        let mut suffix = 2usize;
                        loop {
                            let cand = format!("{scrubbed_k}_{suffix}");
                            if !rebuilt.contains_key(&cand) {
                                break cand;
                            }
                            suffix += 1;
                        }
                    };
                    rebuilt.insert(final_k, v);
                }
                *map = rebuilt;
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

#[cfg(windows)]
fn local_timestamp_compact() -> (String, String) {
    #[repr(C)]
    #[derive(Default)]
    struct SystemTimeWin {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLocalTime(lp_system_time: *mut SystemTimeWin);
    }
    let mut st = SystemTimeWin::default();
    unsafe { GetLocalTime(&mut st) };
    let compact = format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        st.year, st.month, st.day, st.hour, st.minute, st.second
    );
    let iso = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        st.year, st.month, st.day, st.hour, st.minute, st.second
    );
    (compact, iso)
}

#[cfg(not(windows))]
fn local_timestamp_compact() -> (String, String) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    (format!("{secs}"), format!("{secs}"))
}

fn rename_durable_with_retry(tmp: &Path, dest: &Path) -> std::io::Result<()> {
    const ATTEMPTS: u32 = 5;
    for attempt in 0..ATTEMPTS {
        match fs::rename(tmp, dest) {
            Ok(()) => return Ok(()),
            Err(e) => {
                let transient = e.kind() == std::io::ErrorKind::PermissionDenied
                    || cfg!(windows) && e.raw_os_error() == Some(32);
                if transient && attempt + 1 < ATTEMPTS {
                    std::thread::sleep(std::time::Duration::from_millis(25));
                    continue;
                }
                let _ = fs::remove_file(tmp);
                return Err(e);
            }
        }
    }
    unreachable!()
}

fn write_file_durable(tmp: &Path, dest: &Path, bytes: &[u8], label: &str) -> Result<()> {
    let write_res = (|| -> Result<()> {
        let mut file = fs::File::create(tmp).with_context(|| format!("create temp {label}"))?;
        file.write_all(bytes)
            .with_context(|| format!("write temp {label}"))?;
        file.sync_all()
            .with_context(|| format!("sync temp {label}"))?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(tmp);
        return Err(e);
    }
    rename_durable_with_retry(tmp, dest).with_context(|| format!("save {label}"))?;
    Ok(())
}

/// Writes a privacy-scrubbed timestamped JSON diagnostics report to `dir` and returns its path.
pub fn export_diagnostics_report(dir: &Path, summary_json: &Value) -> Result<PathBuf> {
    fs::create_dir_all(dir).context("create diagnostics directory")?;
    let (stamp, created_iso) = local_timestamp_compact();
    let mut report = if let Some(cached_conflicts) = summary_json.get("conflicts").filter(|v| v.is_array())
    {
        json!({
            "format": "airglow-diagnostics",
            "version": 1,
            "created": created_iso,
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "autostart_enabled": is_autostart_enabled(),
            "conflicts": cached_conflicts,
            "summary": summary_json,
        })
    } else {
        let conflicts = detect_conflicting_apps(None);
        json!({
            "format": "airglow-diagnostics",
            "version": 1,
            "created": created_iso,
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "autostart_enabled": is_autostart_enabled(),
            "conflicts": conflicts,
            "summary": summary_json,
        })
    };
    let secrets = collect_env_secrets();
    scrub_diagnostics_json_with_secrets(&mut report, &secrets);
    let scrubbed = serde_json::to_string_pretty(&report)?;
    let path = dir.join(format!("airglow-diagnostics-{stamp}.json"));
    let tmp = path.with_extension("json.tmp");
    write_file_durable(&tmp, &path, scrubbed.as_bytes(), "diagnostics report")?;
    Ok(path)
}

// ------------------------------------------------------------------ Native Windows 11 DWM Titlebar

/// Converts an `[r, g, b]` triple into a Win32 `COLORREF` (`0x00BBGGRR`).
#[inline]
pub fn rgb_to_colorref(rgb: [u8; 3]) -> u32 {
    (rgb[0] as u32) | ((rgb[1] as u32) << 8) | ((rgb[2] as u32) << 16)
}

/// Applies native Windows 11 DWM titlebar tinting (dark mode, caption fill, caption text, and
/// window border color) to all visible top-level windows belonging to the current process with
/// width > 200 px (skipping tiny hidden tray message windows).
///
/// Returns `true` if at least one main application window was found and updated.
#[cfg(windows)]
pub fn apply_window_titlebar_theme(
    caption_rgb: [u8; 3],
    text_rgb: [u8; 3],
    border_rgb: [u8; 3],
    dark_mode: bool,
) -> bool {
    use std::ffi::c_void;

    const DWMWA_USE_IMMERSIVE_DARK_MODE_BEFORE_20H1: u32 = 19;
    const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
    const DWMWA_BORDER_COLOR: u32 = 34;
    const DWMWA_CAPTION_COLOR: u32 = 35;
    const DWMWA_TEXT_COLOR: u32 = 36;

    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOZORDER: u32 = 0x0004;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const SWP_FRAMECHANGED: u32 = 0x0020;

    #[repr(C)]
    #[derive(Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    struct EnumState {
        pid: u32,
        dark: u32,
        caption: u32,
        text: u32,
        border: u32,
        applied: bool,
    }

    type EnumWindowsProc = unsafe extern "system" fn(hwnd: *mut c_void, lparam: isize) -> i32;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcessId() -> u32;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumWindows(lp_enum_func: EnumWindowsProc, lparam: isize) -> i32;
        fn GetWindowThreadProcessId(hwnd: *mut c_void, lpdw_process_id: *mut u32) -> u32;
        fn IsWindowVisible(hwnd: *mut c_void) -> i32;
        fn GetWindowRect(hwnd: *mut c_void, lp_rect: *mut Rect) -> i32;
        fn SetWindowPos(
            hwnd: *mut c_void,
            hwnd_insert_after: *mut c_void,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            u_flags: u32,
        ) -> i32;
    }

    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: *mut c_void,
            dw_attribute: u32,
            pv_attribute: *const c_void,
            cb_attribute: u32,
        ) -> i32;
    }

    unsafe extern "system" fn enum_cb(hwnd: *mut c_void, lparam: isize) -> i32 {
        let state = unsafe { &mut *(lparam as *mut EnumState) };
        let mut win_pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, &mut win_pid) };
        if win_pid != state.pid {
            return 1;
        }
        if unsafe { IsWindowVisible(hwnd) } == 0 {
            return 1;
        }
        let mut rect = Rect::default();
        if unsafe { GetWindowRect(hwnd, &mut rect) } == 0 || (rect.right - rect.left) <= 200 {
            return 1;
        }
        let sz = std::mem::size_of::<u32>() as u32;
        unsafe {
            let hr_dark = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&state.dark as *const u32).cast::<c_void>(),
                sz,
            );
            if hr_dark < 0 {
                // Windows 10 1903/1909 used attribute 19 before 2004 standardized attribute 20.
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_USE_IMMERSIVE_DARK_MODE_BEFORE_20H1,
                    (&state.dark as *const u32).cast::<c_void>(),
                    sz,
                );
            }
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                (&state.border as *const u32).cast::<c_void>(),
                sz,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_CAPTION_COLOR,
                (&state.caption as *const u32).cast::<c_void>(),
                sz,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_TEXT_COLOR,
                (&state.text as *const u32).cast::<c_void>(),
                sz,
            );
            // Force Windows 10 to repaint the non-client titlebar immediately without stealing focus.
            let _ = SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
        state.applied = true;
        1
    }

    let mut state = EnumState {
        pid: unsafe { GetCurrentProcessId() },
        dark: u32::from(dark_mode),
        caption: rgb_to_colorref(caption_rgb),
        text: rgb_to_colorref(text_rgb),
        border: rgb_to_colorref(border_rgb),
        applied: false,
    };
    unsafe {
        let _ = EnumWindows(enum_cb, (&mut state as *mut EnumState) as isize);
    }
    state.applied
}

#[cfg(not(windows))]
pub fn apply_window_titlebar_theme(
    _caption_rgb: [u8; 3],
    _text_rgb: [u8; 3],
    _border_rgb: [u8; 3],
    _dark_mode: bool,
) -> bool {
    false
}

// ------------------------------------------------------------------ Rig Config Backup & Shell Open

#[cfg(windows)]
fn known_desktop_dir() -> Option<PathBuf> {
    use std::ffi::{OsString, c_void};
    use std::os::windows::ffi::OsStringExt;

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    // FOLDERID_Desktop = {B4BFCC3A-DB2C-424C-B029-7FE99A87C641}
    const FOLDERID_DESKTOP: Guid = Guid {
        data1: 0xB4BF_CC3A,
        data2: 0xDB2C,
        data3: 0x424C,
        data4: [0xB0, 0x29, 0x7F, 0xE9, 0x9A, 0x87, 0xC6, 0x41],
    };

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHGetKnownFolderPath(
            rfid: *const Guid,
            dw_flags: u32,
            h_token: *mut c_void,
            ppsz_path: *mut *mut u16,
        ) -> i32;
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoTaskMemFree(pv: *mut c_void);
    }

    let mut raw_ptr: *mut u16 = std::ptr::null_mut();
    let hr = unsafe { SHGetKnownFolderPath(&FOLDERID_DESKTOP, 0, std::ptr::null_mut(), &mut raw_ptr) };
    if raw_ptr.is_null() {
        return None;
    }
    let result = if hr >= 0 {
        let mut len = 0usize;
        while len < 32_768 && unsafe { *raw_ptr.add(len) } != 0 {
            len += 1;
        }
        let slice = unsafe { std::slice::from_raw_parts(raw_ptr, len) };
        (len > 0).then(|| PathBuf::from(OsString::from_wide(slice)))
    } else {
        None
    };
    unsafe { CoTaskMemFree(raw_ptr.cast::<c_void>()) };
    result
}

/// Single recovery bundle kept in the active profile before a manual import.
pub const RIG_RECOVERY_FILE: &str = "airglow-rig-before-import.json";

fn preferred_backup_dir() -> PathBuf {
    #[cfg(windows)]
    if let Some(desktop) = known_desktop_dir()
        && desktop.is_dir()
    {
        return desktop;
    }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let desktop = PathBuf::from(profile).join("Desktop");
        if desktop.is_dir() {
            return desktop;
        }
    }
    default_data_dir()
}

/// Exports the full `AppConfig` as a timestamped `airglow-rig-backup-*.json` bundle to the
/// user's Desktop (falling back to Airglow's config folder) and returns the saved file path.
pub fn export_rig_bundle(cfg: &AppConfig) -> Result<PathBuf> {
    let dir = preferred_backup_dir();
    export_rig_bundle_to_dir(cfg, &dir)
}

/// Exports the full `AppConfig` as a timestamped `airglow-rig-backup-*.json` bundle into `dir`.
pub fn export_rig_bundle_to_dir(cfg: &AppConfig, dir: &Path) -> Result<PathBuf> {
    let (stamp, created) = local_timestamp_compact();
    export_rig_bundle_at(cfg, dir, &stamp, &created)
}

fn export_rig_bundle_at(
    cfg: &AppConfig,
    dir: &Path,
    stamp: &str,
    created: &str,
) -> Result<PathBuf> {
    fs::create_dir_all(dir).context("create rig backup directory")?;
    let bytes = rig_bundle_bytes(cfg, created)?;
    for index in 0..10_000 {
        let suffix = if index == 0 {
            String::new()
        } else {
            format!("-{index}")
        };
        let path = dir.join(format!("airglow-rig-backup-{stamp}{suffix}.json"));
        match write_rig_bundle(&path, &bytes, false) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e).context("save rig backup"),
        }
    }
    bail!("Too many rig backups with the same timestamp. Try again in a moment.")
}

fn ensure_config_restorable(cfg: &AppConfig) -> Result<()> {
    // ConfigStore saves pretty JSON, which may exceed the read limit even when
    // an imported file used compact JSON. Non-finite floats also encode as null.
    let bytes = serde_json::to_vec_pretty(cfg)?;
    if bytes.len() as u64 > crate::config::MAX_CONFIG_FILE_BYTES {
        bail!("Settings would exceed the 4 MiB config limit.");
    }
    serde_json::from_slice::<AppConfig>(&bytes).context("settings could not be reloaded")?;
    Ok(())
}

fn rig_bundle_bytes(cfg: &AppConfig, created: &str) -> Result<Vec<u8>> {
    #[derive(Serialize)]
    struct RigBundleRef<'a> {
        format: &'static str,
        version: u32,
        app_version: &'static str,
        created: &'a str,
        config: &'a AppConfig,
    }

    ensure_config_restorable(cfg)?;
    let bundle = RigBundleRef {
        format: "airglow-rig-bundle",
        version: 1,
        app_version: env!("CARGO_PKG_VERSION"),
        created,
        config: cfg,
    };
    let mut bytes = serde_json::to_vec_pretty(&bundle).context("serialize rig backup")?;
    if bytes.len() as u64 > MAX_RIG_BUNDLE_BYTES {
        bytes = serde_json::to_vec(&bundle).context("serialize compact rig backup")?;
    }
    if bytes.len() as u64 > MAX_RIG_BUNDLE_BYTES {
        bail!("Rig backup would exceed the 4 MiB restore limit.");
    }
    Ok(bytes)
}

fn write_rig_bundle(path: &Path, bytes: &[u8], replace: bool) -> std::io::Result<()> {
    // Skip occupied names before creating a reservation. Repeatedly creating and
    // deleting the same .tmp while another exporter opens it can return Windows
    // ERROR_ACCESS_DENIED instead of AlreadyExists during the pending deletion.
    if !replace && path.try_exists()? {
        return Err(std::io::ErrorKind::AlreadyExists.into());
    }
    let tmp = if replace {
        path.with_extension(format!("json.{}.tmp", std::process::id()))
    } else {
        path.with_extension("json.tmp")
    };
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = match options.open(&tmp) {
        Ok(file) => file,
        // A writer may have published the file since the first check. Only
        // skip a failed reservation if there really is a completed backup.
        Err(_) if !replace && path.try_exists()? => {
            return Err(std::io::ErrorKind::AlreadyExists.into());
        }
        Err(error) => return Err(error),
    };
    let written = (|| {
        // The atomic create_new reservation is ours. Recheck under it because
        // a competing writer could have finished before we acquired it.
        if !replace && path.try_exists()? {
            return Err(std::io::ErrorKind::AlreadyExists.into());
        }
        file.write_all(bytes)?;
        file.sync_all()
    })();
    drop(file);
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    rename_durable_with_retry(&tmp, path)
}

/// Persist an already validated import before the engine applies any live changes.
/// The current snapshot includes edits still waiting for the background config writer.
pub(crate) fn save_import_with_recovery(
    writer: &mut crate::config::ConfigWriter,
    current: &AppConfig,
    imported: &AppConfig,
) -> Result<()> {
    ensure_config_restorable(imported)?;
    let dir = writer.store().dir();
    let path = dir.join(RIG_RECOVERY_FILE);
    let backup = || -> Result<Option<Vec<u8>>> {
        fs::create_dir_all(dir)?;
        // Keep the previous recovery bytes until the config write succeeds. The user
        // may be restoring this very file, so a failed save must not erase the source.
        let previous = if path.try_exists()? {
            Some(read_rig_bytes(&path)?)
        } else {
            None
        };
        let bytes = rig_bundle_bytes(current, &local_timestamp_compact().1)?;
        write_rig_bundle(&path, &bytes, true)?;
        Ok(previous)
    };
    let previous =
        backup().with_context(|| format!("could not save recovery copy {}", path.display()))?;
    if let Err(error) = writer.save_sync(imported) {
        if let Some(previous) = previous {
            write_rig_bundle(&path, &previous, true)
                .context("saving settings and restoring the earlier recovery copy both failed")?;
        }
        return Err(error).context("could not save imported settings");
    }
    Ok(())
}

/// Maximum size (4 MiB) accepted when importing a rig backup bundle or raw config JSON.
pub const MAX_RIG_BUNDLE_BYTES: u64 = 4 * 1024 * 1024;

/// Imports an `AppConfig` from either an `airglow-rig-bundle` backup JSON or a raw `config.json`,
/// enforcing a 4 MiB size cap and normalizing all fields before returning.
pub fn import_rig_bundle(path: &Path) -> Result<AppConfig> {
    let raw = read_rig_bytes(path)?;
    let mut val: Value = serde_json::from_slice(&raw).context("parse rig backup JSON")?;
    let mut cfg: AppConfig = if let Some(inner) = val.get_mut("config").map(Value::take) {
        serde_json::from_value(inner).context("decode rig backup config payload")?
    } else {
        serde_json::from_value(val).context("decode raw Airglow config JSON")?
    };
    cfg.normalize();
    Ok(cfg)
}

fn read_rig_bytes(path: &Path) -> Result<Vec<u8>> {
    use std::io::Read;

    let file =
        fs::File::open(path).with_context(|| format!("read rig backup {}", path.display()))?;
    let meta = file
        .metadata()
        .with_context(|| format!("stat rig backup {}", path.display()))?;
    if meta.len() > MAX_RIG_BUNDLE_BYTES {
        bail!(
            "Rig backup {} exceeds the 4 MiB safety limit ({} bytes)",
            path.display(),
            meta.len()
        );
    }
    let mut raw = Vec::with_capacity((meta.len() as usize).min(MAX_RIG_BUNDLE_BYTES as usize));
    file.take(MAX_RIG_BUNDLE_BYTES + 1)
        .read_to_end(&mut raw)
        .with_context(|| format!("read rig backup {}", path.display()))?;
    if raw.len() as u64 > MAX_RIG_BUNDLE_BYTES {
        bail!(
            "Rig backup {} exceeds the 4 MiB safety limit",
            path.display()
        );
    }
    Ok(raw)
}

#[cfg(windows)]
fn shell_open_path_or_url(target: &str) -> Result<()> {
    const SW_SHOWNORMAL: i32 = 1;
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: *mut core::ffi::c_void,
            lp_operation: *const u16,
            lp_file: *const u16,
            lp_parameters: *const u16,
            lp_directory: *const u16,
            n_show_cmd: i32,
        ) -> isize;
    }
    let op = to_wide_null("open");
    let file = to_wide_null(target);
    let rc = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if rc <= 32 {
        bail!("ShellExecuteW failed with code {rc}");
    }
    Ok(())
}

/// Opens an `http://` or `https://` URL in the user's default web browser.
pub fn open_url(url: &str) -> Result<()> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://"))
        || trimmed.chars().any(char::is_control)
        || !reqwest::Url::parse(trimmed).is_ok_and(|url| url.has_host())
    {
        bail!("Only http:// and https:// URLs can be opened");
    }
    #[cfg(windows)]
    {
        shell_open_path_or_url(trimmed)
    }
    #[cfg(target_os = "linux")]
    {
        linux_desktop::open(std::ffi::OsStr::new(trimmed))
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = trimmed;
        bail!("Opening links is unavailable on this platform")
    }
}

/// Opens the active profile's data folder, including its import recovery file.
pub fn open_config_folder() -> Result<()> {
    let dir = crate::engine::active_profile_dir();
    fs::create_dir_all(&dir).context("ensure config folder exists")?;
    #[cfg(windows)]
    {
        shell_open_path_or_url(&dir.to_string_lossy())
    }
    #[cfg(target_os = "linux")]
    {
        linux_desktop::open(std::path::absolute(dir)?.as_os_str())
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = dir;
        bail!("Opening folders is unavailable on this platform")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_known_conflicts_with_gcc_path_guard_and_vendor_filter() {
        let running = vec![
            ("signalrgb.exe".to_string(), Some(PathBuf::from(r"C:\SignalRGB\SignalRGB.exe"))),
            ("gcc.exe".to_string(), Some(PathBuf::from(r"C:\msys64\mingw64\bin\gcc.exe"))),
            ("lightingservice.exe".to_string(), None),
            ("lghub.exe".to_string(), None),
        ];

        // With no Logitech device lit, G HUB is not flagged; GNU gcc.exe is never flagged.
        let filtered = detect_conflicting_apps_from_list(&running, Some(&["nzxt", "asus"]));
        assert_eq!(filtered.len(), 2);
        assert!(filtered.iter().any(|c| c.name == "SignalRGB" && !c.is_service));
        assert!(filtered.iter().any(|c| c.name == "ASUS Aura service" && c.is_service));
        assert!(!filtered.iter().any(|c| c.name == "Gigabyte Control Center"));
        assert!(!filtered.iter().any(|c| c.name == "Logitech G HUB"));

        // Diagnostics (lit_vendors = None) includes G HUB; Gigabyte gcc.exe path matches.
        let mut with_giga = running;
        with_giga.push((
            "gcc.exe".to_string(),
            Some(PathBuf::from(r"C:\Program Files\GIGABYTE\Control Center\GCC.exe")),
        ));
        let all = detect_conflicting_apps_from_list(&with_giga, None);
        assert_eq!(all.len(), 4);
        assert!(all.iter().any(|c| c.name == "Gigabyte Control Center"));
        assert!(all.iter().any(|c| c.name == "Logitech G HUB"));
    }

    #[test]
    fn refuses_unknown_app_in_close_conflicting_process() {
        assert!(close_conflicting_process("notepad.exe").is_err());
    }

    #[cfg(windows)]
    #[test]
    fn stabilizes_scoop_autostart_paths() {
        let cmd = autostart_command_for_exe(Path::new(
            r"C:\Users\alice\scoop\apps\airglow\2.0.0\Airglow.exe",
        ));
        assert!(cmd.contains(r"scoop\apps\airglow\current\Airglow.exe"));
        assert!(cmd.ends_with(" --background"));
    }

    #[test]
    fn autostart_command_parsing_and_approval_bytes() {
        assert_eq!(
            extract_exe_path_from_command(r#""C:\Program Files\Airglow\Airglow.exe" --background"#),
            Some(PathBuf::from(r"C:\Program Files\Airglow\Airglow.exe"))
        );
        assert_eq!(
            extract_exe_path_from_command(r"C:\Tools\My Apps\Airglow.exe --background"),
            Some(PathBuf::from(r"C:\Tools\My Apps\Airglow.exe"))
        );
        assert_eq!(
            extract_exe_path_from_command(r"C:\Tools\Airglow.exe"),
            Some(PathBuf::from(r"C:\Tools\Airglow.exe"))
        );
        assert_eq!(extract_exe_path_from_command("   "), None);
        assert_eq!(extract_exe_path_from_command(r#""""#), None);

        // StartupApproved\Run binary blobs: even = enabled, odd = disabled.
        assert!(is_startup_approved_bytes_enabled(&[]));
        assert!(is_startup_approved_bytes_enabled(&[0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        assert!(is_startup_approved_bytes_enabled(&[0x06, 0, 0, 0]));
        assert!(!is_startup_approved_bytes_enabled(&[0x03, 0, 0, 0, 0xDC, 0x13, 0x20, 0xCA]));
        assert!(!is_startup_approved_bytes_enabled(&[0x07, 0, 0, 0]));

    }

    #[cfg(windows)]
    #[test]
    fn autostart_command_staleness() {
        // Staleness detection: never hijack a working install from %TEMP% / target\debug / target\release / Downloads.
        let installed = Path::new(r"C:\Tools\Airglow\Airglow.exe");
        let installed_cmd = autostart_command_for_exe(installed);
        let temp_root = Path::new(r"C:\Users\Alice\AppData\Local\Temp");

        assert!(!autostart_command_needs_refresh_inner(
            &installed_cmd,
            installed,
            true,
            Some(temp_root),
        ));
        // Running from %TEMP% (e.g. opened directly from portable .zip) must NEVER overwrite autostart.
        let zip_temp_exe = Path::new(r"C:\Users\Alice\AppData\Local\Temp\Temp1_Airglow.zip\Airglow.exe");
        assert!(!autostart_command_needs_refresh_inner(
            &installed_cmd,
            zip_temp_exe,
            true,
            Some(temp_root),
        ));
        assert!(!autostart_command_needs_refresh_inner(
            &installed_cmd,
            zip_temp_exe,
            false,
            Some(temp_root),
        ));
        // Running from Cargo target\debug or target\release must NEVER overwrite autostart.
        let cargo_debug = Path::new(r"C:\Users\Alice\Desktop\airglow-rs\target\debug\airglow-ui.exe");
        let cargo_release = Path::new(r"C:\Users\Alice\Desktop\airglow-rs\target\release\airglow-ui.exe");
        assert!(!autostart_command_needs_refresh_inner(
            &installed_cmd,
            cargo_debug,
            true,
            Some(temp_root),
        ));
        assert!(!autostart_command_needs_refresh_inner(
            &installed_cmd,
            cargo_release,
            true,
            Some(temp_root),
        ));
        assert!(!autostart_command_needs_refresh_inner(
            &installed_cmd,
            cargo_debug,
            false,
            Some(temp_root),
        ));
        // Running a freshly downloaded copy in Downloads must not hijack a valid installed path.
        let downloads_exe = Path::new(r"C:\Users\Alice\Downloads\Airglow.exe");
        assert!(!autostart_command_needs_refresh_inner(
            &installed_cmd,
            downloads_exe,
            true,
            Some(temp_root),
        ));
        // Missing --background on the same installed exe does refresh.
        let no_bg = format!("\"{}\"", installed.display());
        assert!(autostart_command_needs_refresh_inner(
            &no_bg,
            installed,
            true,
            Some(temp_root),
        ));
        // Broken / deleted existing target refreshes when launched from a permanent folder.
        let deleted_cmd = autostart_command_for_exe(Path::new(r"C:\Old\Airglow.exe"));
        assert!(autostart_command_needs_refresh_inner(
            &deleted_cmd,
            installed,
            false,
            Some(temp_root),
        ));
        // Legacy Airglow 1.x or Downloads entry upgrades when launched from a permanent folder.
        let legacy_1x = autostart_command_for_exe(Path::new(
            r"C:\Users\Alice\AppData\Local\Airglow\current\Airglow.exe",
        ));
        assert!(autostart_command_needs_refresh_inner(
            &legacy_1x,
            installed,
            true,
            Some(temp_root),
        ));
        let downloads_cmd = autostart_command_for_exe(downloads_exe);
        assert!(autostart_command_needs_refresh_inner(
            &downloads_cmd,
            installed,
            true,
            Some(temp_root),
        ));
        // Versioned Scoop entry refreshes to `current`.
        let scoop_ver = r#""C:\Users\Alice\scoop\apps\airglow\2.5.1\Airglow.exe" --background"#;
        let scoop_cur = Path::new(r"C:\Users\Alice\scoop\apps\airglow\2.10.0\Airglow.exe");
        assert!(autostart_command_needs_refresh_inner(
            scoop_ver,
            scoop_cur,
            true,
            Some(temp_root),
        ));

        // Real filesystem check with actual %TEMP% dir verifies end-to-end guard.
        let dir = std::env::temp_dir().join(format!(
            "airglow_autostart_stale_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let exe_in_temp = dir.join("Airglow.exe");
        fs::write(&exe_in_temp, b"stub").unwrap();
        assert!(!autostart_command_needs_refresh(&installed_cmd, &exe_in_temp));
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn known_desktop_folder_resolves_to_existing_directory() {
        let dir = known_desktop_dir().expect("FOLDERID_Desktop should resolve on Windows");
        assert!(dir.is_dir(), "expected Desktop dir to exist: {}", dir.display());
    }

    #[test]
    fn scrubs_user_pc_names_and_openrgb_serials() {
        let secrets = vec![
            r"C:\Users\Alice".to_string(),
            r"C:/Users/Alice".to_string(),
            "Alice".to_string(),
            "DESKTOP-9999".to_string(),
        ];
        let raw = r#"{"path":"C:\Users\Alice\AppData","host":"desktop-9999","zone":"openrgb:keychron-k2-he:1d0068000b51343436363936/z0"}"#;
        let scrubbed = scrub_diagnostics_with_secrets(raw, &secrets);
        assert!(!scrubbed.contains("Alice"));
        assert!(!scrubbed.to_ascii_lowercase().contains("desktop-9999"));
        assert!(!scrubbed.contains("1d0068000b51343436363936"));
        assert!(scrubbed.contains("openrgb:keychron-k2-he:s"));
        assert!(scrubbed.contains("/z0"));

        // JSON-tree scrubbing must never corrupt booleans, numbers, or unrelated words even when
        // %USERNAME% matches a JSON literal or short word like "true", "os", or "max", while
        // scrubbing dynamic map keys (OpenRGB serials, user paths, or matching secret names).
        let mut doc = json!({
            "host_os": "macos",
            "autostart_enabled": true,
            "maximum_rpm": 1800,
            "path": r"C:\Users\true\AppData\Airglow-rs",
            "owner": "true",
            "openrgb:keychron-k2-he:1d0068000b51343436363936/z0": {
                "effect": "solid"
            }
        });
        let tricky_secrets = vec![
            r"C:\Users\true".to_string(),
            "true".to_string(),
            "os".to_string(),
            "max".to_string(),
        ];
        scrub_diagnostics_json_with_secrets(&mut doc, &tricky_secrets);
        let encoded = serde_json::to_string(&doc).expect("valid JSON");
        let parsed: Value = serde_json::from_str(&encoded).expect("remains valid JSON");
        assert_eq!(parsed["autostart_enabled"], json!(true));
        assert_eq!(parsed["host_os"], json!("macos"));
        assert_eq!(parsed["maximum_rpm"], json!(1800));
        assert_eq!(parsed["owner"], json!("<redacted>"));
        assert_eq!(parsed["path"], json!(r"<redacted>\AppData\Airglow-rs"));
        assert!(!encoded.contains("1d0068000b51343436363936"));
        assert!(
            parsed
                .as_object()
                .unwrap()
                .keys()
                .any(|k| k.starts_with("openrgb:keychron-k2-he:s") && k.ends_with("/z0"))
        );
    }

    #[test]
    fn scrubs_non_ascii_utf8_boundaries_url_userinfo_two_char_usernames_and_map_keys() {
        // Non-ASCII UTF-8 char boundaries + Unicode case-insensitive path & bare-word redaction (C-03).
        let secrets = vec![
            r"C:\Users\Jürgen".to_string(),
            "Jürgen".to_string(),
            "ürgen".to_string(),
            "東京".to_string(),
            "li".to_string(),
        ];
        let input = r"Path=C:\Users\JÜRGEN\AppData; Embedded=XJürgenY; äürgenö; A東京B; Exact=jürgen; TwoChar=C:\Users\Li\Desktop; Safe=Liquid,ui_li_safe; Url=http://admin:s3cr3t@192.168.1.50:8085/data.json and HTTPS://tok@[::1]:8085/api?mail=a@b.com";
        let out = scrub_diagnostics_with_secrets(input, &secrets);
        assert!(out.contains(r"Path=<redacted>\AppData"), "out: {out}");
        // Non-boundary multi-byte occurrences must NOT panic and must NOT be partially corrupted!
        assert!(out.contains("Embedded=XJürgenY"), "out: {out}");
        assert!(out.contains("äürgenö"), "out: {out}");
        assert!(out.contains("A東京B"), "out: {out}");
        assert!(out.contains("Exact=<redacted>"), "out: {out}");
        assert!(out.contains(r"TwoChar=C:\Users\<redacted>\Desktop"), "out: {out}");
        assert!(out.contains("Safe=Liquid,ui_li_safe"), "out: {out}");
        assert!(
            out.contains("Url=http://<redacted>@192.168.1.50:8085/data.json"),
            "out: {out}"
        );
        assert!(
            out.contains("HTTPS://<redacted>@[::1]:8085/api?mail=a@b.com"),
            "out: {out}"
        );
        assert!(!out.contains("s3cr3t"), "out: {out}");

        // Object map keys with secrets or colliding redactions scrub cleanly without dropping entries.
        let mut obj = json!({
            r"C:\Users\JÜRGEN\custom.json": "ok",
            "http://user:pass@localhost:8085": 200,
            "li": "first",
            "Jürgen": "second"
        });
        scrub_diagnostics_json_with_secrets(&mut obj, &secrets);
        let map = obj.as_object().unwrap();
        assert_eq!(map.len(), 4);
        assert!(map.contains_key(r"<redacted>\custom.json"));
        assert!(map.contains_key("http://<redacted>@localhost:8085"));
        assert!(map.contains_key("<redacted>"));
        assert!(map.contains_key("<redacted>_2"));
    }

    #[cfg(windows)]
    #[test]
    fn autostart_rejects_temp_and_zip_preview_paths() {
        let temp_root = Path::new(r"C:\Users\Alice\AppData\Local\Temp");
        assert!(
            set_autostart_for_exe(
                true,
                Path::new(r"C:\Users\Alice\AppData\Local\Temp\Temp1_Airglow.zip\Airglow.exe")
            )
            .is_err()
        );
        assert!(
            validate_autostart_exe_path(
                Path::new(r"D:\Downloads\Airglow-windows-x64.zip\Airglow.exe"),
                Some(temp_root)
            )
            .is_err()
        );
        assert!(
            validate_autostart_exe_path(
                Path::new(r"C:\Users\Alice\AppData\Local\Temp\Airglow\Airglow.exe"),
                Some(temp_root)
            )
            .is_err()
        );
        // Normal folders (including Downloads, Program Files, Local\Programs, Templates) are allowed.
        for valid in [
            r"C:\Program Files\Airglow\Airglow.exe",
            r"C:\Users\Alice\AppData\Local\Programs\Airglow\Airglow.exe",
            r"C:\Users\Alice\Downloads\Airglow\Airglow.exe",
            r"C:\Users\Alice\Templates\Airglow.exe",
        ] {
            validate_autostart_exe_path(Path::new(valid), Some(temp_root))
                .unwrap_or_else(|e| panic!("unexpectedly rejected {valid}: {e}"));
        }

    }

    #[test]
    fn autostart_hklm_fallback_respects_disabled_entries() {
        // HKLM fallback when HKCU Run is absent, respecting StartupApproved in both hives.
        let hklm_cmd = r#""C:\Program Files\Airglow\Airglow.exe" --background"#;
        assert!(resolve_autostart_enabled(None, true, Some(hklm_cmd), true, |_| true));
        assert!(!resolve_autostart_enabled(None, true, Some(hklm_cmd), false, |_| true));
        assert!(!resolve_autostart_enabled(None, false, Some(hklm_cmd), true, |_| true));
        assert!(!resolve_autostart_enabled(None, true, Some(hklm_cmd), true, |_| false));

        #[cfg(windows)]
        {
            let expanded = win_reg::expand_env_strings_win32(r"%SystemRoot%\System32\cmd.exe");
            assert!(!expanded.contains("%SystemRoot%"), "expanded: {expanded}");
            assert!(Path::new(&expanded).is_file(), "expected file: {expanded}");
        }
    }

    #[test]
    fn windows_dynamic_lighting_conflict_only_emits_when_lit_vendors_non_empty() {
        let enabled = WindowsDynamicLightingState {
            ambient_lighting_enabled: true,
            controlled_by_foreground: true,
        };
        let fg_off = WindowsDynamicLightingState {
            ambient_lighting_enabled: true,
            controlled_by_foreground: false,
        };
        let disabled = WindowsDynamicLightingState {
            ambient_lighting_enabled: false,
            controlled_by_foreground: false,
        };

        // Never emitted when lit_vendors is None or empty (keeps tests deterministic on Win11).
        assert_eq!(windows_dynamic_lighting_conflict_for_state(enabled, None), None);
        assert_eq!(windows_dynamic_lighting_conflict_for_state(enabled, Some(&[])), None);
        assert_eq!(
            windows_dynamic_lighting_conflict_for_state(disabled, Some(&["asus"])),
            None
        );

        let c1 = windows_dynamic_lighting_conflict_for_state(enabled, Some(&["asus"]))
            .expect("conflict when enabled and hardware lit");
        assert_eq!(c1.name, "Windows Dynamic Lighting");
        assert!(c1.is_service);

        let c2 = windows_dynamic_lighting_conflict_for_state(fg_off, Some(&["keychron"]))
            .expect("conflict when fg control off");
        assert!(c2.conflicts_with.contains("foreground"));
        assert_eq!(
            close_conflicting_process("Windows Dynamic Lighting")
                .unwrap()
                .services,
            vec!["Windows Dynamic Lighting".to_string()]
        );
    }

    #[test]
    fn import_rig_bundle_rejects_files_exceeding_4_mib_cap() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_bundle_size_cap_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let big = dir.join("oversized-bundle.json");
        fs::write(&big, vec![b' '; (MAX_RIG_BUNDLE_BYTES as usize) + 16]).unwrap();
        let err = import_rig_bundle(&big).unwrap_err().to_string();
        assert!(err.contains("4 MiB"), "unexpected err: {err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn idle_and_lock_queries_execute_safely() {
        let idle = idle_seconds();
        assert!(idle.is_finite() && idle >= 0.0);
        let _locked = is_workstation_locked();
    }

    #[test]
    fn exports_scrubbed_diagnostics_report_file() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_diag_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let summary = json!({
            "zone": "openrgb:keychron-k2-he:1d0068000b51343436363936/z0",
            "user_path": std::env::var("USERPROFILE").unwrap_or_default()
        });
        let path = export_diagnostics_report(&dir, &summary).expect("export report");
        assert!(path.is_file());
        let content = fs::read_to_string(&path).expect("read report");
        assert!(!content.contains("1d0068000b51343436363936"));
        if let Ok(user) = std::env::var("USERNAME")
            && user.len() > 2
        {
            assert!(!content.to_ascii_lowercase().contains(&user.to_ascii_lowercase()));
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rgb_to_colorref_packs_bgr_little_endian() {
        assert_eq!(rgb_to_colorref([0x22, 0x1d, 0x30]), 0x0030_1d22);
        assert_eq!(rgb_to_colorref([0xff, 0x00, 0x00]), 0x0000_00ff);
        assert_eq!(rgb_to_colorref([0x00, 0xff, 0x00]), 0x0000_ff00);
        assert_eq!(rgb_to_colorref([0x00, 0x00, 0xff]), 0x00ff_0000);
        assert_eq!(rgb_to_colorref([0xf4, 0x8f, 0xb1]), 0x00b1_8ff4);
    }

    #[test]
    fn rig_bundle_rejects_unrestorable_snapshots() {
        let mut cfg = AppConfig::default();
        cfg.settings.energy_price_eur_kwh = f32::NAN;
        assert!(rig_bundle_bytes(&cfg, "2026-01-01").is_err());
        cfg.settings.energy_price_eur_kwh = 0.4;
        cfg.settings.lhm_url = "x".repeat(crate::config::MAX_CONFIG_FILE_BYTES as usize);
        assert!(
            rig_bundle_bytes(&cfg, "2026-01-01")
                .unwrap_err()
                .to_string()
                .contains("4 MiB")
        );
    }

    fn rig_test_dir(name: &str) -> PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("airglow_rig_{name}_{}_{nonce}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        dir
    }

    #[test]
    fn existing_rig_backup_is_skipped_before_opening_a_reservation() {
        let dir = rig_test_dir("occupied");
        let path = dir.join("existing.json");
        fs::write(&path, b"preserve").unwrap();
        // An unavailable temp path must not interfere with skipping a complete export.
        fs::create_dir(path.with_extension("json.tmp")).unwrap();
        let err = write_rig_bundle(&path, b"new data", false).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(path).unwrap(), b"preserve");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rig_bundle_same_second_exports_do_not_truncate_other_writers() {
        let dir = rig_test_dir("concurrent");
        let stamp = "20261225-180523";
        let created = "2026-12-25T18:05:23";
        let original = dir.join(format!("airglow-rig-backup-{stamp}.json"));
        let reserved = dir.join(format!("airglow-rig-backup-{stamp}-1.json.tmp"));
        fs::write(&original, b"existing backup").unwrap();
        fs::write(&reserved, b"in progress").unwrap();
        let barrier = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            let writers = [17, 26, 42, 75].map(|brightness| {
                let (dir, barrier) = (&dir, &barrier);
                scope.spawn(move || {
                    let mut cfg = AppConfig::default();
                    cfg.scene.brightness = brightness;
                    barrier.wait();
                    let path = export_rig_bundle_at(&cfg, dir, stamp, created).unwrap();
                    (path, brightness)
                })
            });
            let mut paths = BTreeSet::new();
            for worker in writers {
                let (path, brightness) = worker.join().unwrap();
                assert_eq!(
                    import_rig_bundle(&path).unwrap().scene.brightness,
                    brightness
                );
                assert!(paths.insert(path));
            }
        });
        assert_eq!(fs::read(&original).unwrap(), b"existing backup");
        assert_eq!(fs::read(&reserved).unwrap(), b"in progress");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 6);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rig_bundle_failed_config_write_keeps_previous_recovery_source() {
        let dir = rig_test_dir("failed_save");
        // A directory in place of config.json reliably blocks the final rename.
        fs::create_dir(dir.join("config.json")).unwrap();
        let mut writer = crate::config::ConfigStore::new(&dir).into_writer();
        let mut saved = AppConfig::default();
        saved.scene.brightness = 23;
        let recovery = dir.join(RIG_RECOVERY_FILE);
        let source = serde_json::to_vec(&saved).unwrap();
        fs::write(&recovery, &source).unwrap();
        let result = save_import_with_recovery(&mut writer, &AppConfig::default(), &saved);
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("save imported settings")
        );
        assert_eq!(fs::read(&recovery).unwrap(), source);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rig_bundle_export_and_import_roundtrip_and_raw_fallback() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_bundle_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);

        let mut cfg = AppConfig {
            fullscreen_fill_width: true,
            update_channel: crate::config::UpdateChannel::Beta,
            ..AppConfig::default()
        };
        let ws_id = cfg
            .create_workspace("Studio Backup", Some("quiet-studio"))
            .unwrap();
        cfg.add_overview_tile(crate::config::OverviewTileKind::NetUp);

        let exported = export_rig_bundle_to_dir(&cfg, &dir).expect("export rig bundle");
        assert!(exported.is_file());
        assert!(
            exported
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("airglow-rig-backup-")
        );

        let imported = import_rig_bundle(&exported).expect("import rig bundle");
        assert_eq!(imported, cfg);
        assert_eq!(imported.active_workspace_id, ws_id);

        // Also supports raw AppConfig JSON and normalizes empty workspaces
        let mut raw_cfg = AppConfig::default();
        raw_cfg.overview_workspaces.clear();
        raw_cfg.active_workspace_id = "missing".to_string();
        let raw_path = dir.join("raw-config.json");
        fs::write(&raw_path, serde_json::to_string_pretty(&raw_cfg).unwrap()).unwrap();
        let restored = import_rig_bundle(&raw_path).expect("import raw config");
        assert_eq!(restored.overview_workspaces.len(), 1);
        assert_eq!(restored.active_workspace_id, "default");

        // Reject unsafe URL schemes
        assert!(open_url("file:///C:/Windows/System32/cmd.exe").is_err());
        assert!(open_url("javascript:alert(1)").is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_rig_bundle_clamps_fan_duty_floor_and_zone_bounds() {
        use crate::config::{CurvePoint, MIN_FAN_DUTY};
        use crate::geometry::{MAX_ZONE_FANS, MAX_ZONE_LEDS_PER_FAN, ZoneLayout};

        let dir = std::env::temp_dir().join(format!(
            "airglow_bundle_clamp_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let mut cfg = AppConfig::default();
        cfg.settings.fan_failsafe_duty = 0;
        cfg.fan_curves.insert(
            "unsafe".to_string(),
            vec![
                CurvePoint { temp: 30, duty: 0 },
                CurvePoint { temp: 70, duty: 5 },
            ],
        );
        cfg.zones[0].layout = ZoneLayout::Fans {
            fans: 1_000_000_000,
            leds_per_fan: 50_000,
            x: 0.5,
            y: 0.5,
            angle: 0.0,
            size: 0.2,
            reverse: false,
        };
        let path = dir.join("unsafe-config.json");
        fs::write(&path, serde_json::to_string_pretty(&cfg).unwrap()).unwrap();

        let restored = import_rig_bundle(&path).expect("import unsafe config");
        assert_eq!(restored.settings.fan_failsafe_duty, MIN_FAN_DUTY);
        assert!(
            restored.fan_curves["unsafe"]
                .iter()
                .all(|pt| pt.duty >= MIN_FAN_DUTY)
        );
        match restored.zones[0].layout {
            ZoneLayout::Fans {
                fans,
                leds_per_fan,
                ..
            } => {
                assert_eq!(fans, MAX_ZONE_FANS);
                assert_eq!(leds_per_fan, MAX_ZONE_LEDS_PER_FAN);
            }
            _ => panic!("expected fans layout"),
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn win32_process_scanner_finds_current_executable_in_both_modes() {
        let exe_lower = std::env::current_exe()
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()))
            .expect("current exe filename");

        let (all_exes, conflicts) = scan_processes_win32(true, None, true, None);
        let all_set = all_exes.expect("all exes collected");
        assert!(conflicts.is_some());
        assert!(
            all_set.contains(&exe_lower),
            "expected current exe '{exe_lower}' in scanned process set (count={})",
            all_set.len()
        );

        let watched = vec![exe_lower.clone(), "nonexistent_airglow_probe_xyz.exe".to_string()];
        let (matched_exes, _) = scan_processes_win32(false, Some(&watched), false, None);
        let matched_set = matched_exes.expect("matched exes collected");
        assert!(matched_set.contains(&exe_lower));
        assert!(!matched_set.contains("nonexistent_airglow_probe_xyz.exe"));
    }

    #[cfg(windows)]
    #[test]
    fn delete_run_value_treats_missing_run_subkey_as_noop() {
        assert!(!win_reg::should_proceed_delete_open_rc(2).expect("ERROR_FILE_NOT_FOUND is Ok(false)"));
        assert!(win_reg::should_proceed_delete_open_rc(0).expect("ERROR_SUCCESS proceeds"));
        assert!(win_reg::should_proceed_delete_open_rc(5).is_err(), "ERROR_ACCESS_DENIED must fail");
    }
}
