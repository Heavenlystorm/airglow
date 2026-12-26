//! Windows platform integration: single-instance mutex + show wake-up event,
//! system-wide global hotkeys (`Ctrl+Alt+Shift+L / P / A`), Win32 monitor work-area & DPI
//! queries, power/session broadcast listener (`WM_POWERBROADCAST` / `WM_ENDSESSION`), native
//! fatal error dialogs, and STA-COM owned JSON file picker via Win32 `comdlg32`
//! (`GetOpenFileNameW`) with zero extra crate dependencies.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MainWindowWin32State {
    pub maximized: bool,
    pub minimized: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlobalHotkeyAction {
    ToggleLights,
    CycleProfile,
    OpenWindow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerSessionEvent {
    Suspend,
    Resume,
    Shutdown,
}

pub enum SingleInstanceResult {
    Primary(SingleInstanceGuard),
    AlreadyRunning,
}

/// Connected display work area (`rcWork`, excluding taskbar/docked bars) in physical pixels
/// along with its effective Windows DPI scale factor (`dpi / 96.0`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorWorkArea {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub scale_factor: f32,
    pub is_primary: bool,
}

impl MonitorWorkArea {
    #[inline]
    pub fn width(&self) -> i32 {
        (self.right - self.left).max(0)
    }

    #[inline]
    pub fn height(&self) -> i32 {
        (self.bottom - self.top).max(0)
    }

    #[inline]
    pub fn safe_scale(&self) -> f32 {
        if self.scale_factor.is_finite() && self.scale_factor >= 0.5 {
            self.scale_factor.clamp(0.5, 4.0)
        } else {
            1.0
        }
    }

    #[inline]
    pub fn logical_width(&self) -> f32 {
        self.width() as f32 / self.safe_scale()
    }

    #[inline]
    pub fn logical_height(&self) -> f32 {
        self.height() as f32 / self.safe_scale()
    }
}

/// Minimum inner window size matching `open_main_window`.
pub const MIN_WINDOW_LOGICAL_W: f32 = 390.0;
pub const MIN_WINDOW_LOGICAL_H: f32 = 370.0;
/// Allowance in OS-logical pixels for the Win32 decorated titlebar + borders so a fresh or
/// restored window never slips underneath the taskbar or clips off the monitor edge.
const FRAME_MARGIN_LOGICAL_W: f32 = 28.0;
const FRAME_MARGIN_LOGICAL_H: f32 = 56.0;

#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MutexAcquireOutcome {
    Primary,
    AlreadyRunning,
    FailedAllowPrimary,
}

#[cfg(any(windows, test))]
pub(crate) const WIN_ERROR_ACCESS_DENIED: u32 = 5;
#[cfg(any(windows, test))]
pub(crate) const WIN_ERROR_ALREADY_EXISTS: u32 = 183;

/// Pure classifier for `CreateMutexW` results: treats `ERROR_ACCESS_DENIED` (e.g. existing
/// elevated/Admin instance owns the named mutex) as `AlreadyRunning` instead of spawning a
/// duplicate unelevated instance.
#[cfg(any(windows, test))]
pub(crate) fn classify_mutex_acquire(mutex_handle: isize, last_error: u32) -> MutexAcquireOutcome {
    if mutex_handle == 0 {
        if last_error == WIN_ERROR_ACCESS_DENIED {
            MutexAcquireOutcome::AlreadyRunning
        } else {
            MutexAcquireOutcome::FailedAllowPrimary
        }
    } else if last_error == WIN_ERROR_ALREADY_EXISTS {
        MutexAcquireOutcome::AlreadyRunning
    } else {
        MutexAcquireOutcome::Primary
    }
}

pub fn primary_monitor(monitors: &[MonitorWorkArea]) -> Option<&MonitorWorkArea> {
    monitors
        .iter()
        .find(|m| m.is_primary)
        .or_else(|| monitors.first())
}

/// Clamps an OS-logical inner window size so the outer decorated window stays inside `monitor`'s
/// usable work area (`rcWork`), preventing 1080p @ 125%–150% DPI and 1366×768 overflow.
pub fn clamp_window_size_to_work_area(
    desired_logical: (f32, f32),
    monitor: Option<&MonitorWorkArea>,
) -> (f32, f32) {
    let w = if desired_logical.0.is_finite() {
        desired_logical.0
    } else {
        1440.0
    };
    let h = if desired_logical.1.is_finite() {
        desired_logical.1
    } else {
        900.0
    };
    if let Some(m) = monitor
        && m.width() > 0
        && m.height() > 0
    {
        let max_w = (m.logical_width() - FRAME_MARGIN_LOGICAL_W).max(MIN_WINDOW_LOGICAL_W);
        let max_h = (m.logical_height() - FRAME_MARGIN_LOGICAL_H).max(MIN_WINDOW_LOGICAL_H);
        (
            w.clamp(MIN_WINDOW_LOGICAL_W, max_w),
            h.clamp(MIN_WINDOW_LOGICAL_H, max_h),
        )
    } else {
        (
            w.clamp(MIN_WINDOW_LOGICAL_W, 3840.0),
            h.clamp(MIN_WINDOW_LOGICAL_H, 2160.0),
        )
    }
}

/// Returns the OS-logical horizontal titlebar overlap inside `monitor`'s work area if the
/// window at physical `(px, py)` with physical width `pw` has a grabbable titlebar strip there.
fn titlebar_overlap_logical(px: f32, py: f32, pw: f32, monitor: &MonitorWorkArea) -> Option<f32> {
    let scale = monitor.safe_scale();
    let min_visible_w = (120.0 * scale).min((monitor.width() as f32) * 0.5).max(40.0);
    let overlap_x = (px + pw).min(monitor.right as f32) - px.max(monitor.left as f32);
    let titlebar_top_ok = py >= (monitor.top as f32 - 12.0 * scale);
    let titlebar_bot_ok = py + 28.0 * scale <= monitor.bottom as f32;
    if overlap_x >= min_visible_w && titlebar_top_ok && titlebar_bot_ok {
        Some(overlap_x / scale)
    } else {
        None
    }
}

fn centered_logical_pos_on_monitor(
    size_logical: (f32, f32),
    monitor: &MonitorWorkArea,
    position_dpi: f32,
) -> (f32, f32) {
    let m_scale = monitor.safe_scale();
    let outer_pw = (size_logical.0 + FRAME_MARGIN_LOGICAL_W * 0.5) * m_scale;
    let outer_ph = (size_logical.1 + FRAME_MARGIN_LOGICAL_H * 0.75) * m_scale;
    let px = monitor.left as f32 + ((monitor.width() as f32 - outer_pw).max(0.0)) * 0.5;
    let py = monitor.top as f32 + ((monitor.height() as f32 - outer_ph).max(0.0)) * 0.5;
    let safe_dpi = position_dpi.clamp(0.5, 4.0);
    (px / safe_dpi, py / safe_dpi)
}

fn best_monitor_for_pos(
    lx: f32,
    ly: f32,
    desired_size_logical: (f32, f32),
    primary_dpi: f32,
    monitors: &[MonitorWorkArea],
) -> Option<&MonitorWorkArea> {
    let px = lx * primary_dpi;
    let py = ly * primary_dpi;
    // Pick the monitor with the largest visible logical titlebar overlap so a window near the
    // right edge of a left-hand secondary monitor stays owned by that secondary monitor.
    monitors
        .iter()
        .filter_map(|m| {
            let approx_pw = desired_size_logical.0.max(MIN_WINDOW_LOGICAL_W) * m.safe_scale();
            titlebar_overlap_logical(px, py, approx_pw, m).map(|ov| (m, ov))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(m, _)| m)
}

/// Resolves the monitor owning `window_pos_logical` (primary-monitor OS-logical pixels), falling
/// back to the primary monitor when unknown or off-screen.
pub fn monitor_for_window_pos(
    window_pos_logical: Option<(f32, f32)>,
    desired_size_logical: (f32, f32),
    monitors: &[MonitorWorkArea],
) -> Option<&MonitorWorkArea> {
    let primary = primary_monitor(monitors)?;
    if let Some((lx, ly)) = window_pos_logical
        && lx.is_finite()
        && ly.is_finite()
        && let Some(mon) =
            best_monitor_for_pos(lx, ly, desired_size_logical, primary.safe_scale(), monitors)
    {
        return Some(mon);
    }
    Some(primary)
}

#[cfg(any(windows, test))]
const DXGI_ADAPTER_FLAG_REMOTE: u32 = 1;
#[cfg(any(windows, test))]
const DXGI_ADAPTER_FLAG_SOFTWARE: u32 = 2;
#[cfg(any(windows, test))]
const DXGI_VENDOR_MICROSOFT: u32 = 0x1414;

/// Returns `true` only for real hardware GPU adapters (rejecting remote, software, and Microsoft
/// WARP adapters even if a driver omits `DXGI_ADAPTER_FLAG_SOFTWARE`).
#[cfg(any(windows, test))]
fn is_hardware_adapter_desc(vendor_id: u32, flags: u32) -> bool {
    (flags & (DXGI_ADAPTER_FLAG_REMOTE | DXGI_ADAPTER_FLAG_SOFTWARE)) == 0
        && vendor_id != DXGI_VENDOR_MICROSOFT
}

/// Resolves safe initial/restored window geometry against currently connected monitors.
///
/// - `saved_pos_logical` is in primary-monitor OS-logical pixels (`physical_px / primary_dpi`),
///   matching `window::Position::Specific`. `desired_size_logical` is in target OS-logical pixels.
/// - Returns `(clamped_size_logical, resolved_pos_logical, target_os_dpi)`.
/// - If a saved position lies off-screen (e.g. a secondary monitor was disconnected or
///   rearranged), the window is recentered cleanly inside the primary monitor's work area.
/// - Fresh launches (`saved_pos_logical == None`) clamp to and center inside the primary
///   monitor's work area so the window never overflows off-screen or behind the taskbar.
pub fn resolve_window_rect(
    saved_pos_logical: Option<(f32, f32)>,
    desired_size_logical: (f32, f32),
    monitors: &[MonitorWorkArea],
) -> ((f32, f32), Option<(f32, f32)>, f32) {
    let primary = primary_monitor(monitors);
    let Some(primary_mon) = primary else {
        let clamped = clamp_window_size_to_work_area(desired_size_logical, None);
        return (clamped, saved_pos_logical, 1.0);
    };
    let primary_dpi = primary_mon.safe_scale();

    if let Some((lx, ly)) = saved_pos_logical
        && lx.is_finite()
        && ly.is_finite()
    {
        // `iced_winit` converts `Position::Specific(pt)` via `winit::dpi::LogicalPosition`,
        // which multiplies by the initial window's OS DPI (primary monitor).
        if let Some(mon) =
            best_monitor_for_pos(lx, ly, desired_size_logical, primary_dpi, monitors)
        {
            let clamped_size = clamp_window_size_to_work_area(desired_size_logical, Some(mon));
            let mon_scale = mon.safe_scale();
            let outer_pw = (clamped_size.0 + FRAME_MARGIN_LOGICAL_W) * mon_scale;
            let outer_ph = (clamped_size.1 + FRAME_MARGIN_LOGICAL_H) * mon_scale;
            let min_lx = mon.left as f32 / primary_dpi;
            let max_lx = ((mon.right as f32 - outer_pw).max(mon.left as f32)) / primary_dpi;
            let min_ly = mon.top as f32 / primary_dpi;
            let max_ly = ((mon.bottom as f32 - outer_ph).max(mon.top as f32)) / primary_dpi;
            let safe_lx = lx.clamp(min_lx, max_lx);
            let safe_ly = ly.clamp(min_ly, max_ly);
            return (clamped_size, Some((safe_lx, safe_ly)), mon_scale);
        }

        // Saved position is off-screen (monitor disconnected/rearranged) -> recenter on primary.
        let clamped_size = clamp_window_size_to_work_area(desired_size_logical, Some(primary_mon));
        let centered = centered_logical_pos_on_monitor(clamped_size, primary_mon, primary_dpi);
        return (clamped_size, Some(centered), primary_dpi);
    }

    let clamped_size = clamp_window_size_to_work_area(desired_size_logical, Some(primary_mon));
    let centered = centered_logical_pos_on_monitor(clamped_size, primary_mon, primary_dpi);
    (clamped_size, Some(centered), primary_dpi)
}

#[cfg(windows)]
mod imp {
    use super::{
        GlobalHotkeyAction, MainWindowWin32State, MonitorWorkArea, MutexAcquireOutcome,
        PowerSessionEvent, SingleInstanceResult, classify_mutex_acquire,
    };
    use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
    use std::sync::mpsc::{self, Receiver};
    use std::sync::{Arc, Condvar, Mutex, OnceLock};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    static CACHED_MAIN_HWND: AtomicIsize = AtomicIsize::new(0);

    type Handle = isize;

    const WAIT_OBJECT_0: u32 = 0;
    const INFINITE: u32 = 0xFFFF_FFFF;
    const ASFW_ANY: u32 = 0xFFFF_FFFF;
    const UOI_NAME: i32 = 2;
    const GW_OWNER: u32 = 4;
    const EVENT_MODIFY_STATE: u32 = 0x0002;
    const MONITORINFOF_PRIMARY: u32 = 0x0000_0001;
    const MDT_EFFECTIVE_DPI: i32 = 0;
    const LOGPIXELSX: i32 = 88;

    const MOD_ALT: u32 = 0x0001;
    const MOD_CONTROL: u32 = 0x0002;
    const MOD_SHIFT: u32 = 0x0004;
    const MOD_NOREPEAT: u32 = 0x4000;

    const WM_DESTROY: u32 = 0x0002;
    const WM_CLOSE: u32 = 0x0010;
    const WM_QUERYENDSESSION: u32 = 0x0011;
    const WM_QUIT: u32 = 0x0012;
    const WM_ENDSESSION: u32 = 0x0016;
    const WM_NCCREATE: u32 = 0x0081;
    const WM_POWERBROADCAST: u32 = 0x0218;
    const WM_HOTKEY: u32 = 0x0312;

    const PBT_APMSUSPEND: usize = 0x0004;
    const PBT_APMRESUMESUSPEND: usize = 0x0007;
    const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;

    const GWLP_USERDATA: i32 = -21;

    const HK_TOGGLE_LIGHTS: i32 = 1;
    const HK_CYCLE_PROFILE: i32 = 2;
    const HK_OPEN_WINDOW: i32 = 3;

    const VK_A: u32 = 0x41;
    const VK_L: u32 = 0x4C;
    const VK_P: u32 = 0x50;

    const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
    const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;
    const OFN_NOCHANGEDIR: u32 = 0x0000_0008;
    const OFN_EXPLORER: u32 = 0x0008_0000;

    const COINIT_APARTMENTTHREADED: u32 = 0x2;
    const S_OK: i32 = 0;
    const S_FALSE: i32 = 1;
    const SDDL_REVISION_1: u32 = 1;

    #[cfg(not(test))]
    const MB_OK: u32 = 0x0000_0000;
    #[cfg(not(test))]
    const MB_ICONERROR: u32 = 0x0000_0010;
    #[cfg(not(test))]
    const MB_SETFOREGROUND: u32 = 0x0001_0000;
    #[cfg(not(test))]
    const MB_TOPMOST: u32 = 0x0004_0000;

    #[repr(C)]
    pub(super) struct SecurityAttributes {
        n_length: u32,
        lp_security_descriptor: *mut core::ffi::c_void,
        b_inherit_handle: i32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    #[derive(Default)]
    pub(super) struct MonitorInfo {
        cb_size: u32,
        rc_monitor: Rect,
        rc_work: Rect,
        dw_flags: u32,
    }

    #[repr(C)]
    pub(super) struct WndClassExW {
        cb_size: u32,
        style: u32,
        lpfn_wnd_proc: Option<unsafe extern "system" fn(isize, u32, usize, isize) -> isize>,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: isize,
        h_icon: isize,
        h_cursor: isize,
        hbr_background: isize,
        lpsz_menu_name: *const u16,
        lpsz_class_name: *const u16,
        h_icon_sm: isize,
    }

    #[repr(C)]
    struct CreateStructW {
        lp_create_params: *mut core::ffi::c_void,
    }

    #[repr(C)]
    #[derive(Default)]
    struct Msg {
        hwnd: isize,
        message: u32,
        w_param: usize,
        l_param: isize,
        time: u32,
        pt_x: i32,
        pt_y: i32,
    }

    #[repr(C)]
    pub(super) struct OpenFileNameW {
        l_struct_size: u32,
        hwnd_owner: isize,
        h_instance: isize,
        lpstr_filter: *const u16,
        lpstr_custom_filter: *mut u16,
        n_max_cust_filter: u32,
        n_filter_index: u32,
        lpstr_file: *mut u16,
        n_max_file: u32,
        lpstr_file_title: *mut u16,
        n_max_file_title: u32,
        lpstr_initial_dir: *const u16,
        lpstr_title: *const u16,
        flags: u32,
        n_file_offset: u16,
        n_file_extension: u16,
        lpstr_def_ext: *const u16,
        l_cust_data: isize,
        lpfn_hook: isize,
        lp_template_name: *const u16,
        pv_reserved: *mut core::ffi::c_void,
        dw_reserved: u32,
        flags_ex: u32,
    }

    type GetDpiForMonitorFn = unsafe extern "system" fn(isize, i32, *mut u32, *mut u32) -> i32;
    type GetDpiForWindowFn = unsafe extern "system" fn(isize) -> u32;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateMutexW(
            lp_mutex_attributes: *mut core::ffi::c_void,
            b_initial_owner: i32,
            lp_name: *const u16,
        ) -> Handle;
        fn CreateEventW(
            lp_event_attributes: *mut core::ffi::c_void,
            b_manual_reset: i32,
            b_initial_state: i32,
            lp_name: *const u16,
        ) -> Handle;
        fn OpenEventW(
            dw_desired_access: u32,
            b_inherit_handle: i32,
            lp_name: *const u16,
        ) -> Handle;
        fn SetEvent(h_event: Handle) -> i32;
        fn WaitForSingleObject(h_handle: Handle, dw_milliseconds: u32) -> u32;
        fn WaitForMultipleObjects(
            n_count: u32,
            lp_handles: *const Handle,
            b_wait_all: i32,
            dw_milliseconds: u32,
        ) -> u32;
        fn CloseHandle(h_object: Handle) -> i32;
        fn LocalFree(h_mem: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
        fn GetLastError() -> u32;
        fn GetCurrentProcessId() -> u32;
        fn GetCurrentThreadId() -> u32;
        fn GetModuleHandleW(lp_module_name: *const u16) -> isize;
        fn LoadLibraryExW(
            lp_lib_file_name: *const u16,
            h_file: *mut core::ffi::c_void,
            dw_flags: u32,
        ) -> isize;
        fn FreeLibrary(h_lib_module: isize) -> i32;
        fn GetProcAddress(h_module: isize, lp_proc_name: *const u8) -> *const core::ffi::c_void;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumWindows(
            lp_enum_func: unsafe extern "system" fn(isize, isize) -> i32,
            l_param: isize,
        ) -> i32;
        fn EnumDisplayMonitors(
            hdc: isize,
            lprc_clip: *const Rect,
            lpfn_enum: unsafe extern "system" fn(isize, isize, *mut Rect, isize) -> i32,
            dw_data: isize,
        ) -> i32;
        fn GetMonitorInfoW(h_monitor: isize, lpmi: *mut MonitorInfo) -> i32;
        fn GetDC(h_wnd: isize) -> isize;
        fn ReleaseDC(h_wnd: isize, h_dc: isize) -> i32;
        fn FindWindowW(lp_class_name: *const u16, lp_window_name: *const u16) -> isize;
        fn GetWindowThreadProcessId(h_wnd: isize, lpdw_process_id: *mut u32) -> u32;
        fn IsWindow(h_wnd: isize) -> i32;
        fn IsWindowVisible(h_wnd: isize) -> i32;
        fn GetWindow(h_wnd: isize, u_cmd: u32) -> isize;
        fn IsIconic(h_wnd: isize) -> i32;
        fn IsZoomed(h_wnd: isize) -> i32;
        fn GetWindowRect(h_wnd: isize, lp_rect: *mut Rect) -> i32;
        fn GetClientRect(h_wnd: isize, lp_rect: *mut Rect) -> i32;
        fn GetWindowTextW(h_wnd: isize, lp_string: *mut u16, n_max_count: i32) -> i32;
        fn RegisterHotKey(h_wnd: isize, id: i32, fs_modifiers: u32, vk: u32) -> i32;
        fn UnregisterHotKey(h_wnd: isize, id: i32) -> i32;
        fn PeekMessageW(
            lp_msg: *mut Msg,
            h_wnd: isize,
            w_msg_filter_min: u32,
            w_msg_filter_max: u32,
            w_remove_msg: u32,
        ) -> i32;
        fn GetMessageW(
            lp_msg: *mut Msg,
            h_wnd: isize,
            w_msg_filter_min: u32,
            w_msg_filter_max: u32,
        ) -> i32;
        fn TranslateMessage(lp_msg: *const Msg) -> i32;
        fn DispatchMessageW(lp_msg: *const Msg) -> isize;
        fn PostThreadMessageW(
            id_thread: u32,
            msg: u32,
            w_param: usize,
            l_param: isize,
        ) -> i32;
        fn PostMessageW(h_wnd: isize, msg: u32, w_param: usize, l_param: isize) -> i32;
        fn PostQuitMessage(n_exit_code: i32);
        fn RegisterClassExW(lpwcx: *const WndClassExW) -> u16;
        fn CreateWindowExW(
            dw_ex_style: u32,
            lp_class_name: *const u16,
            lp_window_name: *const u16,
            dw_style: u32,
            x: i32,
            y: i32,
            n_width: i32,
            n_height: i32,
            h_wnd_parent: isize,
            h_menu: isize,
            h_instance: isize,
            lp_param: *mut core::ffi::c_void,
        ) -> isize;
        fn DestroyWindow(h_wnd: isize) -> i32;
        fn DefWindowProcW(h_wnd: isize, msg: u32, w_param: usize, l_param: isize) -> isize;
        #[cfg(target_pointer_width = "64")]
        fn SetWindowLongPtrW(h_wnd: isize, n_index: i32, dw_new_long: isize) -> isize;
        #[cfg(target_pointer_width = "64")]
        fn GetWindowLongPtrW(h_wnd: isize, n_index: i32) -> isize;
        #[cfg(target_pointer_width = "32")]
        fn SetWindowLongW(h_wnd: isize, n_index: i32, dw_new_long: i32) -> i32;
        #[cfg(target_pointer_width = "32")]
        fn GetWindowLongW(h_wnd: isize, n_index: i32) -> i32;
        fn AllowSetForegroundWindow(dw_process_id: u32) -> i32;
        fn GetThreadDesktop(dw_thread_id: u32) -> Handle;
        fn GetUserObjectInformationW(
            h_obj: Handle,
            n_index: i32,
            pv_info: *mut core::ffi::c_void,
            n_length: u32,
            lpn_length_needed: *mut u32,
        ) -> i32;
        #[cfg(not(test))]
        fn MessageBoxW(
            h_wnd: isize,
            lp_text: *const u16,
            lp_caption: *const u16,
            u_type: u32,
        ) -> i32;
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn GetDeviceCaps(hdc: isize, index: i32) -> i32;
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(pv_reserved: *mut core::ffi::c_void, dw_coinit: u32) -> i32;
        fn CoUninitialize();
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            string_security_descriptor: *const u16,
            string_sd_revision: u32,
            security_descriptor: *mut *mut core::ffi::c_void,
            security_descriptor_size: *mut u32,
        ) -> i32;
    }

    #[link(name = "comdlg32")]
    unsafe extern "system" {
        fn GetOpenFileNameW(lp_ofn: *mut OpenFileNameW) -> i32;
    }

    #[cfg(target_pointer_width = "64")]
    unsafe fn set_window_userdata(hwnd: isize, data: isize) {
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, data);
        }
    }

    #[cfg(target_pointer_width = "64")]
    unsafe fn get_window_userdata(hwnd: isize) -> isize {
        unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) }
    }

    #[cfg(target_pointer_width = "32")]
    unsafe fn set_window_userdata(hwnd: isize, data: isize) {
        unsafe {
            SetWindowLongW(hwnd, GWLP_USERDATA, data as i32);
        }
    }

    #[cfg(target_pointer_width = "32")]
    unsafe fn get_window_userdata(hwnd: isize) -> isize {
        unsafe { GetWindowLongW(hwnd, GWLP_USERDATA) as isize }
    }

    const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;

    unsafe fn load_system_dll(name: &str) -> isize {
        let dll = to_wide_null(name);
        unsafe { LoadLibraryExW(dll.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) }
    }

    fn get_dpi_for_monitor_fn() -> Option<GetDpiForMonitorFn> {
        static FN: OnceLock<Option<GetDpiForMonitorFn>> = OnceLock::new();
        *FN.get_or_init(|| {
            let hmod = unsafe { load_system_dll("shcore.dll") };
            if hmod == 0 {
                return None;
            }
            let proc = unsafe { GetProcAddress(hmod, c"GetDpiForMonitor".as_ptr().cast::<u8>()) };
            if proc.is_null() {
                None
            } else {
                Some(unsafe { std::mem::transmute::<*const core::ffi::c_void, GetDpiForMonitorFn>(proc) })
            }
        })
    }

    fn get_dpi_for_window_fn() -> Option<GetDpiForWindowFn> {
        static FN: OnceLock<Option<GetDpiForWindowFn>> = OnceLock::new();
        *FN.get_or_init(|| {
            let dll = to_wide_null("user32.dll");
            let hmod = unsafe { GetModuleHandleW(dll.as_ptr()) };
            if hmod == 0 {
                return None;
            }
            let proc = unsafe { GetProcAddress(hmod, c"GetDpiForWindow".as_ptr().cast::<u8>()) };
            if proc.is_null() {
                None
            } else {
                Some(unsafe { std::mem::transmute::<*const core::ffi::c_void, GetDpiForWindowFn>(proc) })
            }
        })
    }

    fn system_dpi_scale() -> f32 {
        let dc = unsafe { GetDC(0) };
        if dc == 0 {
            return 1.0;
        }
        let dpi = unsafe { GetDeviceCaps(dc, LOGPIXELSX) };
        unsafe {
            ReleaseDC(0, dc);
        }
        if dpi >= 48 {
            (dpi as f32 / 96.0).clamp(0.5, 4.0)
        } else {
            1.0
        }
    }

    /// Enumerates all connected displays with their usable work areas (`rcWork`, excluding
    /// taskbar) in physical pixels and per-monitor DPI scale factors.
    pub fn query_monitors() -> Vec<MonitorWorkArea> {
        struct EnumMonitorsCtx {
            monitors: Vec<MonitorWorkArea>,
            dpi_fn: Option<GetDpiForMonitorFn>,
            fallback_scale: f32,
        }

        unsafe extern "system" fn enum_monitor_cb(
            hmonitor: isize,
            _hdc: isize,
            _rect: *mut Rect,
            lparam: isize,
        ) -> i32 {
            if lparam == 0 {
                return 0;
            }
            let ctx = unsafe { &mut *(lparam as *mut EnumMonitorsCtx) };
            let mut mi = MonitorInfo {
                cb_size: std::mem::size_of::<MonitorInfo>() as u32,
                ..Default::default()
            };
            if unsafe { GetMonitorInfoW(hmonitor, &mut mi) } == 0 {
                return 1;
            }
            let scale = if let Some(f) = ctx.dpi_fn {
                let mut dpi_x: u32 = 0;
                let mut dpi_y: u32 = 0;
                if unsafe { f(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) } == S_OK
                    && dpi_x >= 48
                {
                    (dpi_x as f32 / 96.0).clamp(0.5, 4.0)
                } else {
                    ctx.fallback_scale
                }
            } else {
                ctx.fallback_scale
            };
            ctx.monitors.push(MonitorWorkArea {
                left: mi.rc_work.left,
                top: mi.rc_work.top,
                right: mi.rc_work.right,
                bottom: mi.rc_work.bottom,
                scale_factor: scale,
                is_primary: (mi.dw_flags & MONITORINFOF_PRIMARY) != 0,
            });
            1
        }

        let mut ctx = EnumMonitorsCtx {
            monitors: Vec::new(),
            dpi_fn: get_dpi_for_monitor_fn(),
            fallback_scale: system_dpi_scale(),
        };
        unsafe {
            let _ = EnumDisplayMonitors(
                0,
                std::ptr::null(),
                enum_monitor_cb,
                (&mut ctx as *mut EnumMonitorsCtx) as isize,
            );
        }
        ctx.monitors
    }

    /// Returns `true` when Windows Explorer's taskbar window (`Shell_TrayWnd`) is present,
    /// guarding `--background` launches at early Windows logon against missing tray icons.
    pub fn is_shell_taskbar_ready() -> bool {
        let cls = to_wide_null("Shell_TrayWnd");
        unsafe { FindWindowW(cls.as_ptr(), std::ptr::null()) != 0 }
    }

    /// Shows a native Win32 modal error dialog (no-op in unit tests and headless snapshot runs).
    pub fn show_fatal_error_dialog(title: &str, body: &str) {
        #[cfg(test)]
        {
            let _ = (title, body);
        }
        #[cfg(not(test))]
        {
            if std::env::var_os("AIRGLOW_NO_ERROR_DIALOG").is_some()
                || std::env::var_os("AIRGLOW_DEV_SNAPSHOT").is_some()
            {
                return;
            }
            let title_w = to_wide_null(title);
            let body_w = to_wide_null(body);
            unsafe {
                let _ = MessageBoxW(
                    0,
                    body_w.as_ptr(),
                    title_w.as_ptr(),
                    MB_OK | MB_ICONERROR | MB_SETFOREGROUND | MB_TOPMOST,
                );
            }
        }
    }

    pub(super) fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub(super) fn decode_wide_null(buf: &[u16]) -> Option<String> {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        if len == 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..len]))
    }

    pub(super) fn single_instance_object_names(desktop_name: Option<&str>) -> (String, String) {
        let trimmed = desktop_name.map(str::trim).unwrap_or("");
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("default") {
            return (
                "Local\\AirglowSingleInstanceMutex".to_string(),
                "Local\\AirglowShowWindowEvent".to_string(),
            );
        }
        let sanitized: String = trimmed
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .take(48)
            .collect();
        if sanitized.is_empty() {
            return (
                "Local\\AirglowSingleInstanceMutex".to_string(),
                "Local\\AirglowShowWindowEvent".to_string(),
            );
        }
        (
            format!("Local\\AirglowSingleInstanceMutex_{sanitized}"),
            format!("Local\\AirglowShowWindowEvent_{sanitized}"),
        )
    }

    fn current_desktop_name() -> Option<String> {
        let desktop = unsafe { GetThreadDesktop(GetCurrentThreadId()) };
        if desktop == 0 {
            return None;
        }
        let mut needed: u32 = 0;
        let _ = unsafe {
            GetUserObjectInformationW(desktop, UOI_NAME, std::ptr::null_mut(), 0, &mut needed)
        };
        if needed < 2 {
            return None;
        }
        let mut buf = vec![0u16; (needed as usize).div_ceil(2)];
        let ok = unsafe {
            GetUserObjectInformationW(
                desktop,
                UOI_NAME,
                buf.as_mut_ptr().cast(),
                (buf.len() * 2) as u32,
                &mut needed,
            )
        };
        if ok == 0 {
            return None;
        }
        decode_wide_null(&buf)
    }

    /// Clears the cached main-window `HWND` (call on `WindowClosed`).
    pub fn invalidate_cached_main_window() {
        CACHED_MAIN_HWND.store(0, Ordering::Relaxed);
    }

    /// Synchronously inspects the process's visible top-level Airglow window via Win32
    /// (`IsZoomed` / `IsIconic`) so resize/close handlers can reliably distinguish maximized
    /// and minimized states without racing asynchronous window queries.
    /// Caches the resolved `HWND` in `CACHED_MAIN_HWND` so move/resize bursts avoid `EnumWindows`.
    pub fn query_main_window_state() -> Option<MainWindowWin32State> {
        let our_pid = unsafe { GetCurrentProcessId() };
        let cached = CACHED_MAIN_HWND.load(Ordering::Relaxed);
        if cached != 0 {
            let mut pid: u32 = 0;
            let valid = unsafe {
                IsWindow(cached) != 0
                    && IsWindowVisible(cached) != 0
                    && GetWindow(cached, GW_OWNER) == 0
                    && {
                        GetWindowThreadProcessId(cached, &mut pid);
                        pid == our_pid
                    }
            };
            if valid {
                return Some(MainWindowWin32State {
                    maximized: unsafe { IsZoomed(cached) } != 0,
                    minimized: unsafe { IsIconic(cached) } != 0,
                });
            }
            CACHED_MAIN_HWND.store(0, Ordering::Relaxed);
        }

        struct EnumCtx {
            pid: u32,
            titled_match: Option<(isize, MainWindowWin32State)>,
            fallback_match: Option<(isize, MainWindowWin32State)>,
        }

        unsafe extern "system" fn enum_proc(hwnd: isize, lparam: isize) -> i32 {
            const AIRGLOW_PREFIX: [u16; 7] = [
                b'A' as u16,
                b'i' as u16,
                b'r' as u16,
                b'g' as u16,
                b'l' as u16,
                b'o' as u16,
                b'w' as u16,
            ];
            if lparam == 0 {
                return 0;
            }
            let ctx = unsafe { &mut *(lparam as *mut EnumCtx) };
            let mut pid: u32 = 0;
            unsafe {
                GetWindowThreadProcessId(hwnd, &mut pid);
            }
            if pid != ctx.pid {
                return 1;
            }
            if unsafe { IsWindowVisible(hwnd) } == 0 {
                return 1;
            }
            if unsafe { GetWindow(hwnd, GW_OWNER) } != 0 {
                return 1;
            }
            let minimized = unsafe { IsIconic(hwnd) } != 0;
            let maximized = unsafe { IsZoomed(hwnd) } != 0;
            let mut title_buf = [0u16; 32];
            let title_len = unsafe {
                GetWindowTextW(hwnd, title_buf.as_mut_ptr(), title_buf.len() as i32)
            };
            if title_len >= AIRGLOW_PREFIX.len() as i32
                && title_buf[..AIRGLOW_PREFIX.len()] == AIRGLOW_PREFIX
            {
                ctx.titled_match = Some((
                    hwnd,
                    MainWindowWin32State {
                        maximized,
                        minimized,
                    },
                ));
                return 0;
            }
            if ctx.fallback_match.is_none() {
                if minimized {
                    ctx.fallback_match = Some((
                        hwnd,
                        MainWindowWin32State {
                            maximized,
                            minimized,
                        },
                    ));
                } else {
                    let mut rect = Rect::default();
                    if unsafe { GetWindowRect(hwnd, &mut rect) } != 0
                        && rect.right - rect.left >= 200
                        && rect.bottom - rect.top >= 200
                    {
                        ctx.fallback_match = Some((
                            hwnd,
                            MainWindowWin32State {
                                maximized,
                                minimized,
                            },
                        ));
                    }
                }
            }
            1
        }

        let mut ctx = EnumCtx {
            pid: our_pid,
            titled_match: None,
            fallback_match: None,
        };
        unsafe {
            EnumWindows(enum_proc, (&mut ctx as *mut EnumCtx) as isize);
        }
        let found = ctx.titled_match.or(ctx.fallback_match);
        if let Some((hwnd, state)) = found {
            CACHED_MAIN_HWND.store(hwnd, Ordering::Relaxed);
            Some(state)
        } else {
            None
        }
    }

    /// Returns the active visible top-level Airglow `HWND` (or `0` when closed to tray).
    pub fn main_window_hwnd() -> isize {
        let our_pid = unsafe { GetCurrentProcessId() };
        let cached = CACHED_MAIN_HWND.load(Ordering::Relaxed);
        if cached != 0 {
            let mut pid: u32 = 0;
            let valid = unsafe {
                IsWindow(cached) != 0
                    && IsWindowVisible(cached) != 0
                    && GetWindow(cached, GW_OWNER) == 0
                    && {
                        GetWindowThreadProcessId(cached, &mut pid);
                        pid == our_pid
                    }
            };
            if valid {
                return cached;
            }
        }
        let _ = query_main_window_state();
        CACHED_MAIN_HWND.load(Ordering::Relaxed)
    }

    /// Current drawable area in physical pixels, excluding the title bar and borders.
    pub fn query_main_window_client_pixels() -> Option<(u32, u32)> {
        let hwnd = main_window_hwnd();
        let mut rect = Rect::default();
        if hwnd == 0 || unsafe { GetClientRect(hwnd, &mut rect) } == 0 {
            return None;
        }
        // GetClientRect sets the top-left corner to (0, 0).
        (rect.right > 0 && rect.bottom > 0).then_some((rect.right as u32, rect.bottom as u32))
    }

    /// Returns the OS DPI scale factor (`dpi / 96.0`) for Airglow's visible main window.
    pub fn query_main_window_dpi_scale() -> Option<f32> {
        let hwnd = main_window_hwnd();
        if hwnd == 0 {
            return None;
        }
        let dpi = get_dpi_for_window_fn().map(|f| unsafe { f(hwnd) }).unwrap_or(0);
        if dpi >= 48 {
            Some((dpi as f32 / 96.0).clamp(0.5, 4.0))
        } else {
            Some(system_dpi_scale())
        }
    }

    struct OwnedSecurityDescriptor(*mut core::ffi::c_void);

    impl Drop for OwnedSecurityDescriptor {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = LocalFree(self.0);
                }
                self.0 = std::ptr::null_mut();
            }
        }
    }

    /// Creates the named single-instance wake event with an explicit DACL + Medium integrity
    /// label so an unelevated `Airglow.exe` launch can `OpenEventW(EVENT_MODIFY_STATE)` and
    /// `SetEvent` to wake an already-running elevated (Admin) instance.
    pub(super) fn create_cross_uac_event(event_name: &[u16]) -> Handle {
        // SYSTEM / Built-in Administrators / Owner get full access; Interactive and Authenticated
        // Users in the same session get SYNCHRONIZE | EVENT_MODIFY_STATE (0x00100002).
        // `S:(ML;;NW;;;ME)` lowers the Mandatory Integrity Label from High -> Medium so Medium
        // integrity processes are not blocked by No-Write-Up when signaling an elevated instance.
        const SDDL_WITH_LABEL: &str =
            "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;OW)(A;;0x00100002;;;IU)(A;;0x00100002;;;AU)S:(ML;;NW;;;ME)";
        const SDDL_DACL_ONLY: &str =
            "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;OW)(A;;0x00100002;;;IU)(A;;0x00100002;;;AU)";

        for sddl in [SDDL_WITH_LABEL, SDDL_DACL_ONLY] {
            let sddl_w = to_wide_null(sddl);
            let mut sd: *mut core::ffi::c_void = std::ptr::null_mut();
            let ok = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl_w.as_ptr(),
                    SDDL_REVISION_1,
                    &mut sd,
                    std::ptr::null_mut(),
                )
            };
            if ok != 0 && !sd.is_null() {
                let _sd_guard = OwnedSecurityDescriptor(sd);
                let mut sa = SecurityAttributes {
                    n_length: std::mem::size_of::<SecurityAttributes>() as u32,
                    lp_security_descriptor: sd,
                    b_inherit_handle: 0,
                };
                let ev = unsafe {
                    CreateEventW(
                        (&mut sa as *mut SecurityAttributes).cast(),
                        0,
                        0,
                        event_name.as_ptr(),
                    )
                };
                if ev != 0 {
                    return ev;
                }
            }
        }
        unsafe { CreateEventW(std::ptr::null_mut(), 0, 0, event_name.as_ptr()) }
    }

    #[cfg(test)]
    pub(super) unsafe fn open_event_modify_state_for_test(name: *const u16) -> Handle {
        unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name) }
    }

    #[cfg(test)]
    pub(super) unsafe fn signal_and_wait_for_test(created: Handle, opened: Handle) -> bool {
        let ok = unsafe { SetEvent(opened) != 0 };
        let waited = unsafe { WaitForSingleObject(created, 200) == WAIT_OBJECT_0 };
        unsafe {
            CloseHandle(opened);
            CloseHandle(created);
        }
        ok && waited
    }

    pub struct SingleInstanceGuard {
        mutex: Handle,
        show_event: Handle,
        stop_event: Handle,
        show_requested: Arc<AtomicBool>,
        watcher_started: bool,
        watcher: Option<JoinHandle<()>>,
    }

    unsafe impl Send for SingleInstanceGuard {}

    impl SingleInstanceGuard {
        pub fn acquire(signal_existing_to_show: bool) -> SingleInstanceResult {
            let (mut mutex_str, mut event_str) =
                single_instance_object_names(current_desktop_name().as_deref());
            // Dev/preview builds can run beside the installed app under their own instance tag.
            if let Ok(tag) = std::env::var("AIRGLOW_INSTANCE_TAG") {
                let tag: String = tag
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                    .take(32)
                    .collect();
                if !tag.is_empty() {
                    mutex_str = format!("{mutex_str}_{tag}");
                    event_str = format!("{event_str}_{tag}");
                }
            }
            let mutex_name = to_wide_null(&mutex_str);
            let event_name = to_wide_null(&event_str);

            let mutex = unsafe { CreateMutexW(std::ptr::null_mut(), 0, mutex_name.as_ptr()) };
            let last_err = unsafe { GetLastError() };
            match classify_mutex_acquire(mutex, last_err) {
                MutexAcquireOutcome::FailedAllowPrimary => {
                    // Unexpected non-permission failure: allow app to launch cleanly.
                    return SingleInstanceResult::Primary(Self {
                        mutex: 0,
                        show_event: 0,
                        stop_event: 0,
                        show_requested: Arc::new(AtomicBool::new(false)),
                        watcher_started: false,
                        watcher: None,
                    });
                }
                MutexAcquireOutcome::AlreadyRunning => {
                    if signal_existing_to_show {
                        // Prefer `OpenEventW(EVENT_MODIFY_STATE)` first so unelevated launches can
                        // signal an elevated instance's cross-UAC wake event without needing
                        // `EVENT_ALL_ACCESS`.
                        let mut ev =
                            unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, event_name.as_ptr()) };
                        if ev == 0 && mutex != 0 {
                            ev = unsafe {
                                CreateEventW(std::ptr::null_mut(), 0, 0, event_name.as_ptr())
                            };
                        }
                        if ev != 0 {
                            unsafe {
                                let _ = AllowSetForegroundWindow(ASFW_ANY);
                                let _ = SetEvent(ev);
                                CloseHandle(ev);
                            }
                        }
                    }
                    if mutex != 0 {
                        unsafe {
                            CloseHandle(mutex);
                        }
                    }
                    return SingleInstanceResult::AlreadyRunning;
                }
                MutexAcquireOutcome::Primary => {}
            }
            let show_event = create_cross_uac_event(&event_name);

            SingleInstanceResult::Primary(Self {
                mutex,
                show_event,
                stop_event: 0,
                show_requested: Arc::new(AtomicBool::new(false)),
                watcher_started: false,
                watcher: None,
            })
        }

        /// Starts a zero-polling background waiter thread blocked on the Win32
        /// single-instance show event and invokes `on_show` whenever another launch
        /// asks this instance to present its window.
        pub fn start_show_watcher(&mut self, on_show: Arc<dyn Fn() + Send + Sync>) {
            if self.show_event == 0 || self.watcher.is_some() {
                return;
            }
            let stop_event =
                unsafe { CreateEventW(std::ptr::null_mut(), 1, 0, std::ptr::null()) };
            if stop_event == 0 {
                return;
            }
            let show_ev = self.show_event;
            let flag = Arc::clone(&self.show_requested);
            match thread::Builder::new()
                .name("airglow-single-instance".to_string())
                .spawn(move || {
                    let handles = [show_ev, stop_event];
                    loop {
                        let res = unsafe {
                            WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE)
                        };
                        if res == WAIT_OBJECT_0 {
                            flag.store(true, Ordering::Release);
                            on_show();
                        } else {
                            break;
                        }
                    }
                }) {
                Ok(handle) => {
                    self.stop_event = stop_event;
                    self.watcher = Some(handle);
                    self.watcher_started = true;
                }
                Err(_) => unsafe {
                    CloseHandle(stop_event);
                },
            }
        }

        pub fn poll_show_requested(&self) -> bool {
            if self.watcher_started {
                return self.show_requested.swap(false, Ordering::AcqRel);
            }
            if self.show_event == 0 {
                return false;
            }
            unsafe { WaitForSingleObject(self.show_event, 0) == WAIT_OBJECT_0 }
        }
    }

    impl Drop for SingleInstanceGuard {
        fn drop(&mut self) {
            if self.stop_event != 0 {
                unsafe {
                    let _ = SetEvent(self.stop_event);
                }
            }
            if let Some(h) = self.watcher.take() {
                let _ = h.join();
            }
            if self.stop_event != 0 {
                unsafe {
                    CloseHandle(self.stop_event);
                }
                self.stop_event = 0;
            }
            if self.show_event != 0 {
                unsafe {
                    CloseHandle(self.show_event);
                }
                self.show_event = 0;
            }
            if self.mutex != 0 {
                unsafe {
                    CloseHandle(self.mutex);
                }
                self.mutex = 0;
            }
        }
    }

    pub struct GlobalHotkeyManager {
        rx: Receiver<GlobalHotkeyAction>,
        thread_id: Arc<AtomicU32>,
        stop: Arc<AtomicBool>,
        join: Option<JoinHandle<()>>,
    }

    impl GlobalHotkeyManager {
        #[allow(dead_code)]
        pub fn start() -> Self {
            Self::start_with_wakeup(Arc::new(|| {}))
        }

        pub fn start_with_wakeup(on_event: Arc<dyn Fn() + Send + Sync>) -> Self {
            let (tx, rx) = mpsc::channel();
            let thread_id = Arc::new(AtomicU32::new(0));
            let stop = Arc::new(AtomicBool::new(false));
            let tid_w = Arc::clone(&thread_id);
            let stop_r = Arc::clone(&stop);

            let join = thread::Builder::new()
                .name("airglow-hotkeys".to_string())
                .spawn(move || {
                    let mut msg = Msg::default();
                    unsafe {
                        PeekMessageW(&mut msg, 0, 0, 0, 0);
                        tid_w.store(GetCurrentThreadId(), Ordering::Release);
                    }
                    if stop_r.load(Ordering::Acquire) {
                        return;
                    }

                    let mods = MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT;
                    unsafe {
                        let _ = RegisterHotKey(0, HK_TOGGLE_LIGHTS, mods, VK_L);
                        let _ = RegisterHotKey(0, HK_CYCLE_PROFILE, mods, VK_P);
                        let _ = RegisterHotKey(0, HK_OPEN_WINDOW, mods, VK_A);
                    }

                    while !stop_r.load(Ordering::Acquire) {
                        let res = unsafe { GetMessageW(&mut msg, 0, 0, 0) };
                        if res <= 0 {
                            break;
                        }
                        if msg.message == WM_HOTKEY {
                            let action = match msg.w_param as i32 {
                                HK_TOGGLE_LIGHTS => Some(GlobalHotkeyAction::ToggleLights),
                                HK_CYCLE_PROFILE => Some(GlobalHotkeyAction::CycleProfile),
                                HK_OPEN_WINDOW => Some(GlobalHotkeyAction::OpenWindow),
                                _ => None,
                            };
                            if let Some(act) = action {
                                if tx.send(act).is_err() {
                                    break;
                                }
                                on_event();
                            }
                        }
                    }

                    unsafe {
                        let _ = UnregisterHotKey(0, HK_TOGGLE_LIGHTS);
                        let _ = UnregisterHotKey(0, HK_CYCLE_PROFILE);
                        let _ = UnregisterHotKey(0, HK_OPEN_WINDOW);
                    }
                })
                .ok();

            Self {
                rx,
                thread_id,
                stop,
                join,
            }
        }

        pub fn poll_actions(&self) -> Vec<GlobalHotkeyAction> {
            let mut out = Vec::new();
            while let Ok(act) = self.rx.try_recv() {
                out.push(act);
            }
            out
        }
    }

    impl Drop for GlobalHotkeyManager {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            let mut tid = self.thread_id.load(Ordering::Acquire);
            if tid == 0 && self.join.is_some() {
                for _ in 0..25 {
                    thread::sleep(Duration::from_millis(2));
                    tid = self.thread_id.load(Ordering::Acquire);
                    if tid != 0 {
                        break;
                    }
                }
            }
            if tid != 0 {
                unsafe {
                    let _ = PostThreadMessageW(tid, WM_QUIT, 0, 0);
                }
            }
            if let Some(h) = self.join.take() {
                let _ = h.join();
            }
        }
    }

    struct PowerWindowContext {
        tx: mpsc::Sender<PowerSessionEvent>,
        on_event: Arc<dyn Fn() + Send + Sync>,
        ack: Arc<(Mutex<u64>, Condvar)>,
        stop: Arc<AtomicBool>,
        last_resume: Mutex<Option<Instant>>,
    }

    unsafe extern "system" fn power_session_wndproc(
        hwnd: isize,
        msg: u32,
        w_param: usize,
        l_param: isize,
    ) -> isize {
        match msg {
            WM_NCCREATE => {
                if l_param != 0 {
                    let cs = unsafe { &*(l_param as *const CreateStructW) };
                    unsafe {
                        set_window_userdata(hwnd, cs.lp_create_params as isize);
                    }
                }
                return 1;
            }
            WM_QUERYENDSESSION => return 1,
            WM_ENDSESSION => {
                if w_param != 0 {
                    let ptr = unsafe { get_window_userdata(hwnd) } as *const PowerWindowContext;
                    if !ptr.is_null() {
                        let ctx = unsafe { &*ptr };
                        let start_gen = ctx.ack.0.lock().map(|g| *g).unwrap_or(0);
                        let _ = ctx.tx.send(PowerSessionEvent::Shutdown);
                        (ctx.on_event)();
                        // Briefly wait for the app/engine to release fans to BIOS Auto and
                        // black out LEDs before returning from WM_ENDSESSION.
                        if let Ok(mut guard) = ctx.ack.0.lock() {
                            let deadline = Instant::now() + Duration::from_millis(850);
                            while *guard == start_gen && !ctx.stop.load(Ordering::Acquire) {
                                let rem = deadline.saturating_duration_since(Instant::now());
                                if rem.is_zero() {
                                    break;
                                }
                                match ctx.ack.1.wait_timeout(guard, rem) {
                                    Ok((g, _)) => guard = g,
                                    Err(_) => break,
                                }
                            }
                        }
                    }
                }
                return 0;
            }
            WM_POWERBROADCAST => {
                let ptr = unsafe { get_window_userdata(hwnd) } as *const PowerWindowContext;
                if !ptr.is_null() {
                    let ctx = unsafe { &*ptr };
                    match w_param {
                        PBT_APMSUSPEND => {
                            let start_gen = ctx.ack.0.lock().map(|g| *g).unwrap_or(0);
                            let _ = ctx.tx.send(PowerSessionEvent::Suspend);
                            (ctx.on_event)();
                            if let Ok(mut guard) = ctx.ack.0.lock() {
                                let deadline = Instant::now() + Duration::from_millis(300);
                                while *guard == start_gen && !ctx.stop.load(Ordering::Acquire) {
                                    let rem = deadline.saturating_duration_since(Instant::now());
                                    if rem.is_zero() {
                                        break;
                                    }
                                    match ctx.ack.1.wait_timeout(guard, rem) {
                                        Ok((g, _)) => guard = g,
                                        Err(_) => break,
                                    }
                                }
                            }
                        }
                        PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => {
                            let now = Instant::now();
                            let dedup = ctx
                                .last_resume
                                .lock()
                                .map(|mut last| {
                                    let dup = last.is_some_and(|t| {
                                        now.saturating_duration_since(t) < Duration::from_millis(750)
                                    });
                                    if !dup {
                                        *last = Some(now);
                                    }
                                    dup
                                })
                                .unwrap_or(false);
                            if !dedup {
                                let _ = ctx.tx.send(PowerSessionEvent::Resume);
                                (ctx.on_event)();
                            }
                        }
                        _ => {}
                    }
                }
                return 1;
            }
            WM_CLOSE => {
                unsafe {
                    DestroyWindow(hwnd);
                }
                return 0;
            }
            WM_DESTROY => {
                unsafe {
                    PostQuitMessage(0);
                }
                return 0;
            }
            _ => {}
        }
        unsafe { DefWindowProcW(hwnd, msg, w_param, l_param) }
    }

    /// Lightweight hidden top-level Win32 message window running on its own thread so
    /// `WM_POWERBROADCAST` (sleep/resume) and `WM_ENDSESSION` (shutdown/logoff) are delivered
    /// reliably even when Airglow's main window is closed to the system tray.
    pub struct PowerSessionMonitor {
        rx: Receiver<PowerSessionEvent>,
        hwnd: Arc<AtomicIsize>,
        ack: Arc<(Mutex<u64>, Condvar)>,
        stop: Arc<AtomicBool>,
        join: Option<JoinHandle<()>>,
    }

    impl PowerSessionMonitor {
        pub fn start_with_wakeup(on_event: Arc<dyn Fn() + Send + Sync>) -> Self {
            let (tx, rx) = mpsc::channel();
            let hwnd_cell = Arc::new(AtomicIsize::new(0));
            let ack = Arc::new((Mutex::new(0u64), Condvar::new()));
            let stop = Arc::new(AtomicBool::new(false));
            let hwnd_w = Arc::clone(&hwnd_cell);
            let ack_w = Arc::clone(&ack);
            let stop_w = Arc::clone(&stop);

            let join = thread::Builder::new()
                .name("airglow-power-session".to_string())
                .spawn(move || {
                    let class_name = to_wide_null("AirglowPowerSessionHiddenWindow");
                    let title = to_wide_null("AirglowPowerSession");
                    let hinst = unsafe { GetModuleHandleW(std::ptr::null()) };
                    let wc = WndClassExW {
                        cb_size: std::mem::size_of::<WndClassExW>() as u32,
                        style: 0,
                        lpfn_wnd_proc: Some(power_session_wndproc),
                        cb_cls_extra: 0,
                        cb_wnd_extra: 0,
                        h_instance: hinst,
                        h_icon: 0,
                        h_cursor: 0,
                        hbr_background: 0,
                        lpsz_menu_name: std::ptr::null(),
                        lpsz_class_name: class_name.as_ptr(),
                        h_icon_sm: 0,
                    };
                    unsafe {
                        let _ = RegisterClassExW(&wc);
                    }
                    let ctx = Box::new(PowerWindowContext {
                        tx,
                        on_event,
                        ack: ack_w,
                        stop: Arc::clone(&stop_w),
                        last_resume: Mutex::new(None),
                    });
                    let ctx_ptr = Box::into_raw(ctx);
                    // Top-level hidden window (hWndParent = 0, no WS_VISIBLE) — required because
                    // Windows does not broadcast WM_POWERBROADCAST / WM_ENDSESSION to HWND_MESSAGE.
                    let hwnd = unsafe {
                        CreateWindowExW(
                            0,
                            class_name.as_ptr(),
                            title.as_ptr(),
                            0,
                            0,
                            0,
                            0,
                            0,
                            0,
                            0,
                            hinst,
                            ctx_ptr.cast(),
                        )
                    };
                    if hwnd == 0 {
                        unsafe {
                            drop(Box::from_raw(ctx_ptr));
                        }
                        return;
                    }
                    hwnd_w.store(hwnd, Ordering::Release);
                    if stop_w.load(Ordering::Acquire) {
                        unsafe {
                            DestroyWindow(hwnd);
                        }
                    } else {
                        let mut msg = Msg::default();
                        while unsafe { GetMessageW(&mut msg, 0, 0, 0) } > 0 {
                            unsafe {
                                TranslateMessage(&msg);
                                DispatchMessageW(&msg);
                            }
                        }
                    }
                    hwnd_w.store(0, Ordering::Release);
                    unsafe {
                        set_window_userdata(hwnd, 0);
                        drop(Box::from_raw(ctx_ptr));
                    }
                })
                .ok();

            Self {
                rx,
                hwnd: hwnd_cell,
                ack,
                stop,
                join,
            }
        }

        pub fn poll_events(&self) -> Vec<PowerSessionEvent> {
            let mut out = Vec::new();
            while let Ok(ev) = self.rx.try_recv() {
                out.push(ev);
            }
            out
        }

        pub fn notify_handled(&self) {
            if let Ok(mut g) = self.ack.0.lock() {
                *g = g.wrapping_add(1);
                self.ack.1.notify_all();
            }
        }
    }

    impl Drop for PowerSessionMonitor {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            self.notify_handled();
            let mut hwnd = self.hwnd.load(Ordering::Acquire);
            if hwnd == 0 && self.join.is_some() {
                for _ in 0..25 {
                    thread::sleep(Duration::from_millis(2));
                    hwnd = self.hwnd.load(Ordering::Acquire);
                    if hwnd != 0 {
                        break;
                    }
                }
            }
            if hwnd != 0 {
                unsafe {
                    let _ = PostMessageW(hwnd, WM_CLOSE, 0, 0);
                }
            }
            if let Some(h) = self.join.take() {
                let _ = h.join();
            }
        }
    }

    struct StaComGuard(bool);
    impl Drop for StaComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    pub fn pick_json_backup_file() -> Option<String> {
        let hr = unsafe { CoInitializeEx(std::ptr::null_mut(), COINIT_APARTMENTTHREADED) };
        let _com = StaComGuard(hr == S_OK || hr == S_FALSE);

        let mut filter: Vec<u16> = "Airglow Backup (*.json)\0*.json\0All Files (*.*)\0*.*\0\0"
            .encode_utf16()
            .collect();
        let title = to_wide_null("Select Airglow Rig Backup (.json)");
        let def_ext = to_wide_null("json");
        let mut file_buf = vec![0u16; 4096];

        // Runs on a Tokio blocking worker thread (not the winit UI thread), so leave `hwnd_owner`
        // as 0 to avoid cross-thread modal input-queue attachment or teardown deadlocks if the
        // main window closes to tray / quits while the dialog is open.
        let mut ofn = OpenFileNameW {
            l_struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
            hwnd_owner: 0,
            h_instance: 0,
            lpstr_filter: filter.as_mut_ptr(),
            lpstr_custom_filter: std::ptr::null_mut(),
            n_max_cust_filter: 0,
            n_filter_index: 1,
            lpstr_file: file_buf.as_mut_ptr(),
            n_max_file: file_buf.len() as u32,
            lpstr_file_title: std::ptr::null_mut(),
            n_max_file_title: 0,
            lpstr_initial_dir: std::ptr::null(),
            lpstr_title: title.as_ptr(),
            flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
            n_file_offset: 0,
            n_file_extension: 0,
            lpstr_def_ext: def_ext.as_ptr(),
            l_cust_data: 0,
            lpfn_hook: 0,
            lp_template_name: std::ptr::null(),
            pv_reserved: std::ptr::null_mut(),
            dw_reserved: 0,
            flags_ex: 0,
        };

        let ok = unsafe { GetOpenFileNameW(&mut ofn) != 0 };
        if ok {
            decode_wide_null(&file_buf)
        } else {
            None
        }
    }

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    // `IID_IDXGIFactory1` = {770aae78-f26f-4dba-a829-253c83d1b387}
    const IID_IDXGI_FACTORY1: Guid = Guid {
        data1: 0x770a_ae78,
        data2: 0xf26f,
        data3: 0x4dba,
        data4: [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87],
    };

    #[repr(C)]
    #[derive(Default)]
    #[allow(dead_code)]
    struct Luid {
        low_part: u32,
        high_part: i32,
    }

    #[repr(C)]
    #[allow(dead_code)]
    pub(super) struct DxgiAdapterDesc1 {
        description: [u16; 128],
        vendor_id: u32,
        device_id: u32,
        sub_sys_id: u32,
        revision: u32,
        dedicated_video_memory: usize,
        dedicated_system_memory: usize,
        shared_system_memory: usize,
        adapter_luid: Luid,
        flags: u32,
    }

    impl Default for DxgiAdapterDesc1 {
        fn default() -> Self {
            Self {
                description: [0; 128],
                vendor_id: 0,
                device_id: 0,
                sub_sys_id: 0,
                revision: 0,
                dedicated_video_memory: 0,
                dedicated_system_memory: 0,
                shared_system_memory: 0,
                adapter_luid: Luid::default(),
                flags: 0,
            }
        }
    }

    struct LoadedLibrary(isize);

    impl Drop for LoadedLibrary {
        fn drop(&mut self) {
            if self.0 != 0 {
                unsafe {
                    let _ = FreeLibrary(self.0);
                }
            }
        }
    }

    struct ComUnknown(*mut core::ffi::c_void);

    impl ComUnknown {
        #[inline]
        unsafe fn vtable_slot(&self, idx: usize) -> *const core::ffi::c_void {
            unsafe {
                let vtbl = *(self.0 as *const *const *const core::ffi::c_void);
                *vtbl.add(idx)
            }
        }
    }

    impl Drop for ComUnknown {
        fn drop(&mut self) {
            if !self.0.is_null() {
                type ReleaseFn = unsafe extern "system" fn(*mut core::ffi::c_void) -> u32;
                unsafe {
                    let release = std::mem::transmute::<*const core::ffi::c_void, ReleaseFn>(
                        self.vtable_slot(2),
                    );
                    let _ = release(self.0);
                }
                self.0 = std::ptr::null_mut();
            }
        }
    }

    #[allow(dead_code)]
    struct DxgiOutput(ComUnknown);

    struct DxgiAdapter1(ComUnknown);

    impl DxgiAdapter1 {
        fn get_desc1(&self) -> Option<DxgiAdapterDesc1> {
            type GetDesc1Fn =
                unsafe extern "system" fn(*mut core::ffi::c_void, *mut DxgiAdapterDesc1) -> i32;
            let mut desc = DxgiAdapterDesc1::default();
            // `IDXGIAdapter1::GetDesc1` is vtable slot 10 (`IUnknown(3) + IDXGIObject(4) + IDXGIAdapter(3)`).
            let hr = unsafe {
                let get_desc1 = std::mem::transmute::<*const core::ffi::c_void, GetDesc1Fn>(
                    self.0.vtable_slot(10),
                );
                get_desc1(self.0.0, &mut desc)
            };
            (hr == S_OK).then_some(desc)
        }

        fn enum_outputs(&self, index: u32) -> Option<DxgiOutput> {
            type EnumOutputsFn = unsafe extern "system" fn(
                *mut core::ffi::c_void,
                u32,
                *mut *mut core::ffi::c_void,
            ) -> i32;
            let mut raw = std::ptr::null_mut();
            // `IDXGIAdapter::EnumOutputs` is vtable slot 7 (`IUnknown(3) + IDXGIObject(4)`).
            let hr = unsafe {
                let enum_outputs = std::mem::transmute::<*const core::ffi::c_void, EnumOutputsFn>(
                    self.0.vtable_slot(7),
                );
                enum_outputs(self.0.0, index, &mut raw)
            };
            if hr == S_OK && !raw.is_null() {
                Some(DxgiOutput(ComUnknown(raw)))
            } else {
                None
            }
        }
    }

    struct DxgiFactory1(ComUnknown);

    impl DxgiFactory1 {
        fn enum_adapters1(&self, index: u32) -> Option<DxgiAdapter1> {
            type EnumAdapters1Fn = unsafe extern "system" fn(
                *mut core::ffi::c_void,
                u32,
                *mut *mut core::ffi::c_void,
            ) -> i32;
            let mut raw = std::ptr::null_mut();
            // `IDXGIFactory1::EnumAdapters1` is vtable slot 12 (`IUnknown(3) + IDXGIObject(4) + IDXGIFactory(5)`).
            let hr = unsafe {
                let enum_adapters1 =
                    std::mem::transmute::<*const core::ffi::c_void, EnumAdapters1Fn>(
                        self.0.vtable_slot(12),
                    );
                enum_adapters1(self.0.0, index, &mut raw)
            };
            if hr == S_OK && !raw.is_null() {
                Some(DxgiAdapter1(ComUnknown(raw)))
            } else {
                None
            }
        }
    }

    const IID_ID3D12_DEVICE: Guid = Guid {
        data1: 0x1898_19f1,
        data2: 0x1db6,
        data3: 0x4b57,
        data4: [0xbe, 0x54, 0x18, 0x21, 0x33, 0x9b, 0x85, 0xf7],
    };

    const D3D_FEATURE_LEVEL_11_0: u32 = 0xb000;

    /// Returns `true` when DXGI adapter `0` (the adapter driving Windows' primary desktop
    /// output) is a non-software GPU with an attached display output.
    pub fn primary_dxgi_adapter_is_hardware_with_output() -> bool {
        let _dxgi_lib = LoadedLibrary(unsafe { load_system_dll("dxgi.dll") });
        if _dxgi_lib.0 == 0 {
            return false;
        }
        let proc =
            unsafe { GetProcAddress(_dxgi_lib.0, c"CreateDXGIFactory1".as_ptr().cast::<u8>()) };
        if proc.is_null() {
            return false;
        }
        type CreateDxgiFactory1Fn =
            unsafe extern "system" fn(*const Guid, *mut *mut core::ffi::c_void) -> i32;
        let create_factory =
            unsafe { std::mem::transmute::<*const core::ffi::c_void, CreateDxgiFactory1Fn>(proc) };

        let mut factory_raw = std::ptr::null_mut();
        let hr = unsafe { create_factory(&IID_IDXGI_FACTORY1, &mut factory_raw) };
        if hr != S_OK || factory_raw.is_null() {
            return false;
        }
        let factory = DxgiFactory1(ComUnknown(factory_raw));
        let Some(adapter) = factory.enum_adapters1(0) else {
            return false;
        };
        let Some(desc) = adapter.get_desc1() else {
            return false;
        };
        if !super::is_hardware_adapter_desc(desc.vendor_id, desc.flags) {
            return false;
        }
        let Some(_output) = adapter.enum_outputs(0) else {
            return false;
        };
        true
    }

    /// Probes DXGI hardware adapters and D3D12 support so clean Windows machines (including
    /// VMs, RDP sessions, Microsoft Basic Display Adapter, and older DX11-only GPUs) never
    /// fail startup with a hard-coded `WGPU_BACKEND=dx12`.
    pub fn probe_graphics_startup() -> super::GraphicsStartupChoice {
        let _dxgi_lib = LoadedLibrary(unsafe { load_system_dll("dxgi.dll") });
        if _dxgi_lib.0 == 0 {
            return super::GraphicsStartupChoice::SoftwareTinySkia;
        }
        let proc =
            unsafe { GetProcAddress(_dxgi_lib.0, c"CreateDXGIFactory1".as_ptr().cast::<u8>()) };
        if proc.is_null() {
            return super::GraphicsStartupChoice::SoftwareTinySkia;
        }
        type CreateDxgiFactory1Fn =
            unsafe extern "system" fn(*const Guid, *mut *mut core::ffi::c_void) -> i32;
        let create_factory =
            unsafe { std::mem::transmute::<*const core::ffi::c_void, CreateDxgiFactory1Fn>(proc) };

        let mut factory_raw = std::ptr::null_mut();
        let hr = unsafe { create_factory(&IID_IDXGI_FACTORY1, &mut factory_raw) };
        if hr != S_OK || factory_raw.is_null() {
            return super::GraphicsStartupChoice::SoftwareTinySkia;
        }
        let factory = DxgiFactory1(ComUnknown(factory_raw));

        type D3d12CreateDeviceFn = unsafe extern "system" fn(
            *mut core::ffi::c_void,
            u32,
            *const Guid,
            *mut *mut core::ffi::c_void,
        ) -> i32;
        let _d3d12_lib = LoadedLibrary(unsafe { load_system_dll("d3d12.dll") });
        let d3d12_create = if _d3d12_lib.0 != 0 {
            let p =
                unsafe { GetProcAddress(_d3d12_lib.0, c"D3D12CreateDevice".as_ptr().cast::<u8>()) };
            (!p.is_null())
                .then(|| unsafe { std::mem::transmute::<*const core::ffi::c_void, D3d12CreateDeviceFn>(p) })
        } else {
            None
        };

        let mut any_hardware = false;
        let mut any_dx12_hardware = false;
        let mut primary_is_hw_with_output = false;

        for idx in 0..16u32 {
            let Some(adapter) = factory.enum_adapters1(idx) else {
                break;
            };
            let Some(desc) = adapter.get_desc1() else {
                continue;
            };
            if !super::is_hardware_adapter_desc(desc.vendor_id, desc.flags) {
                continue;
            }
            any_hardware = true;
            if idx == 0 && adapter.enum_outputs(0).is_some() {
                primary_is_hw_with_output = true;
            }
            if !any_dx12_hardware
                && let Some(create_dev) = d3d12_create
            {
                // Passing `ppDevice = null` probes D3D12 feature level 11.0 support without
                // allocating a full GPU device (`S_FALSE` / `S_OK` => `hr >= 0`).
                let hr = unsafe {
                    create_dev(
                        adapter.0.0,
                        D3D_FEATURE_LEVEL_11_0,
                        &IID_ID3D12_DEVICE,
                        std::ptr::null_mut(),
                    )
                };
                if hr >= 0 {
                    any_dx12_hardware = true;
                }
            }
        }

        super::classify_graphics_startup(
            any_hardware,
            any_dx12_hardware,
            primary_is_hw_with_output,
        )
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{GlobalHotkeyAction, MainWindowWin32State, MonitorWorkArea};
    #[cfg(not(target_os = "linux"))]
    use super::{PowerSessionEvent, SingleInstanceResult};
    #[cfg(target_os = "linux")]
    pub use crate::platform_linux::{SingleInstanceGuard, PowerSessionMonitor};
    use std::sync::Arc;

    pub fn invalidate_cached_main_window() {}

    pub fn query_main_window_state() -> Option<MainWindowWin32State> {
        None
    }

    pub fn main_window_hwnd() -> isize {
        0
    }

    pub fn query_main_window_client_pixels() -> Option<(u32, u32)> {
        None
    }

    pub fn query_main_window_dpi_scale() -> Option<f32> {
        None
    }

    pub fn query_monitors() -> Vec<MonitorWorkArea> {
        #[cfg(target_os = "linux")]
        { crate::linux_monitors::query_monitors() }
        #[cfg(not(target_os = "linux"))]
        Vec::new()
    }

    pub fn is_shell_taskbar_ready() -> bool {
        true
    }

    pub fn show_fatal_error_dialog(title: &str, body: &str) {
        eprintln!("{title}\n{body}");
    }

    #[cfg(not(target_os = "linux"))]
    pub struct SingleInstanceGuard;

    #[cfg(not(target_os = "linux"))]
    impl SingleInstanceGuard {
        pub fn acquire(_signal_existing_to_show: bool) -> SingleInstanceResult {
            SingleInstanceResult::Primary(Self)
        }

        pub fn start_show_watcher(&mut self, _on_show: Arc<dyn Fn() + Send + Sync>) {}

        pub fn poll_show_requested(&self) -> bool {
            false
        }
    }

    pub struct GlobalHotkeyManager;

    impl GlobalHotkeyManager {
        #[allow(dead_code)]
        pub fn start() -> Self {
            Self
        }

        pub fn start_with_wakeup(_on_event: Arc<dyn Fn() + Send + Sync>) -> Self {
            Self
        }

        pub fn poll_actions(&self) -> Vec<GlobalHotkeyAction> {
            Vec::new()
        }
    }

    #[cfg(not(target_os = "linux"))]
    pub struct PowerSessionMonitor;

    #[cfg(not(target_os = "linux"))]
    impl PowerSessionMonitor {
        pub fn start_with_wakeup(_on_event: Arc<dyn Fn() + Send + Sync>) -> Self {
            Self
        }

        pub fn poll_events(&self) -> Vec<PowerSessionEvent> {
            Vec::new()
        }

        pub fn notify_handled(&self) {}
    }

    pub fn pick_json_backup_file() -> Option<String> {
        #[cfg(target_os = "linux")]
        {
            rfd::FileDialog::new()
                .set_title("Choose an Airglow backup")
                .add_filter("Airglow backup", &["json"])
                .pick_file()?
                .into_os_string()
                .into_string()
                .ok()
        }
        #[cfg(not(target_os = "linux"))]
        { None }
    }

    pub fn primary_dxgi_adapter_is_hardware_with_output() -> bool {
        false
    }

    pub fn probe_graphics_startup() -> super::GraphicsStartupChoice {
        super::GraphicsStartupChoice::AutoHardware
    }
}

/// Startup graphics backend selection probed from DXGI + D3D12 before iced initializes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphicsStartupChoice {
    /// At least one hardware GPU supports Direct3D 12 feature level 11.0+.
    Dx12Hardware { power_pref: &'static str },
    /// A hardware GPU exists, but D3D12 is unavailable (e.g. DX11-only GPU); let wgpu pick
    /// Vulkan/GL or fall back cleanly instead of forcing `WGPU_BACKEND=dx12`.
    AutoHardware,
    /// No hardware GPU adapter was found (VM, RDP, Microsoft Basic Display Adapter / WARP);
    /// start directly on `tiny-skia` software rendering for fast, reliable display.
    SoftwareTinySkia,
}

pub fn classify_graphics_startup(
    any_hardware: bool,
    any_dx12_hardware: bool,
    primary_is_hw_with_output: bool,
) -> GraphicsStartupChoice {
    if !any_hardware {
        GraphicsStartupChoice::SoftwareTinySkia
    } else if any_dx12_hardware {
        GraphicsStartupChoice::Dx12Hardware {
            power_pref: choose_wgpu_power_pref(primary_is_hw_with_output),
        }
    } else {
        GraphicsStartupChoice::AutoHardware
    }
}

pub use imp::{
    GlobalHotkeyManager, PowerSessionMonitor, SingleInstanceGuard, invalidate_cached_main_window,
    is_shell_taskbar_ready, main_window_hwnd, pick_json_backup_file, probe_graphics_startup,
    query_main_window_client_pixels, query_main_window_dpi_scale, query_main_window_state,
    query_monitors, show_fatal_error_dialog,
};

/// Returns the primary monitor's OS DPI scale factor (`dpi / 96.0`), defaulting to `1.0`.
pub fn primary_monitor_dpi_scale() -> f32 {
    let monitors = query_monitors();
    primary_monitor(&monitors)
        .map(MonitorWorkArea::safe_scale)
        .unwrap_or(1.0)
}

/// Maps whether DXGI adapter `0` is a hardware GPU with an attached output to the default
/// `WGPU_POWER_PREF` value when unset:
/// - `true`: `"none"` preserves DXGI's primary display adapter order in `wgpu-core` (picking
///   the dGPU on desktops with an unused iGPU, the iGPU on hybrid laptops, and honoring
///   Windows Graphics Settings).
/// - `false`: `"high"` avoids software/headless adapters on headless or RDP-primary systems.
pub fn choose_wgpu_power_pref(primary_is_hardware_with_output: bool) -> &'static str {
    if primary_is_hardware_with_output {
        "none"
    } else {
        "high"
    }
}

/// Resolves the default `WGPU_POWER_PREF` via DXGI when the user has not set `WGPU_POWER_PREF`.
pub fn default_wgpu_power_pref() -> &'static str {
    choose_wgpu_power_pref(imp::primary_dxgi_adapter_is_hardware_with_output())
}

#[cfg(test)]
mod tests {
    #[cfg(all(windows, target_pointer_width = "64"))]
    #[test]
    fn openfilenamew_matches_win64_abi_size() {
        assert_eq!(std::mem::size_of::<super::imp::OpenFileNameW>(), 152);
        assert_eq!(std::mem::size_of::<super::imp::MonitorInfo>(), 40);
        assert_eq!(std::mem::size_of::<super::imp::WndClassExW>(), 80);
        assert_eq!(std::mem::size_of::<super::imp::SecurityAttributes>(), 24);
        assert_eq!(std::mem::size_of::<super::imp::DxgiAdapterDesc1>(), 312);
    }

    #[test]
    fn choose_wgpu_power_pref_selects_none_for_hardware_primary_and_high_otherwise() {
        assert_eq!(super::choose_wgpu_power_pref(true), "none");
        assert_eq!(super::choose_wgpu_power_pref(false), "high");
    }

    #[test]
    fn classify_graphics_startup_handles_dx12_dx11_and_software_adapters() {
        use super::{GraphicsStartupChoice, classify_graphics_startup};
        assert_eq!(
            classify_graphics_startup(true, true, true),
            GraphicsStartupChoice::Dx12Hardware { power_pref: "none" }
        );
        assert_eq!(
            classify_graphics_startup(true, true, false),
            GraphicsStartupChoice::Dx12Hardware { power_pref: "high" }
        );
        assert_eq!(
            classify_graphics_startup(true, false, true),
            GraphicsStartupChoice::AutoHardware
        );
        assert_eq!(
            classify_graphics_startup(false, false, false),
            GraphicsStartupChoice::SoftwareTinySkia
        );
    }

    #[test]
    fn resolve_window_rect_clamps_bottom_right_overflow_inside_work_area() {
        use super::{MonitorWorkArea, resolve_window_rect};
        let mon = MonitorWorkArea {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
            scale_factor: 1.0,
            is_primary: true,
        };
        // Saved near the right/bottom edge so most of a 1440x900 window would extend off-screen
        // even though a 220px slice of the titlebar is still inside the monitor.
        let (sz, pos, _) = resolve_window_rect(Some((1700.0, 900.0)), (1440.0, 900.0), &[mon]);
        let (x, y) = pos.expect("clamped position");
        assert!(
            x + sz.0 <= 1920.0 + 0.5 && x >= 0.0,
            "x={x}, w={} should fit inside 0..1920",
            sz.0
        );
        assert!(
            y + sz.1 <= 1040.0 + 0.5 && y >= 0.0,
            "y={y}, h={} should fit inside 0..1040",
            sz.1
        );
    }

    #[cfg(windows)]
    #[test]
    fn default_wgpu_power_pref_probes_dxgi_cleanly() {
        let pref = super::default_wgpu_power_pref();
        println!("detected default WGPU_POWER_PREF={pref}");
        assert!(matches!(pref, "none" | "high"));
    }

    #[cfg(windows)]
    #[test]
    fn cross_uac_event_sddl_creates_and_signals_with_modify_state() {
        let pid = std::process::id();
        let name = super::imp::to_wide_null(&format!("Local\\AirglowCrossUacEventTest_{pid}"));
        let created = super::imp::create_cross_uac_event(&name);
        assert_ne!(created, 0, "create_cross_uac_event should succeed");

        let opened = unsafe { super::imp::open_event_modify_state_for_test(name.as_ptr()) };
        assert_ne!(opened, 0, "OpenEventW(EVENT_MODIFY_STATE) should succeed");
        let signaled = unsafe { super::imp::signal_and_wait_for_test(created, opened) };
        assert!(signaled, "SetEvent on opened handle should wake created handle");
    }

    #[test]
    fn resolve_window_rect_preserves_mixed_dpi_secondary_monitors() {
        use super::{MonitorWorkArea, resolve_window_rect};

        // Case A: Primary 4K @ 150% (0..3840) + right 1080p @ 100% (3840..5760)
        // Window at phys_x=4000, phys_y=120 is saved in primary_dpi-logical: (4000/1.5, 120/1.5).
        let primary_4k = MonitorWorkArea {
            left: 0,
            top: 0,
            right: 3840,
            bottom: 2100,
            scale_factor: 1.5,
            is_primary: true,
        };
        let right_1080 = MonitorWorkArea {
            left: 3840,
            top: 0,
            right: 5760,
            bottom: 1040,
            scale_factor: 1.0,
            is_primary: false,
        };
        let (_, pos_a, dpi_a) = resolve_window_rect(
            Some((4000.0 / 1.5, 80.0 / 1.5)),
            (1440.0, 900.0),
            &[primary_4k, right_1080],
        );
        let (ax, ay) = pos_a.expect("pos_a");
        assert!((ax * 1.5 - 4000.0).abs() < 0.5);
        assert!((ay * 1.5 - 80.0).abs() < 0.5);
        assert!((dpi_a - 1.0).abs() < 0.01);

        // Case B: Primary 1080p @ 100% (0..1920) + right 4K @ 150% (1920..5760)
        // Window at phys_x=2400, phys_y=150 is saved in primary_dpi-logical: (2400, 150).
        let primary_1080 = MonitorWorkArea {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
            scale_factor: 1.0,
            is_primary: true,
        };
        let right_4k = MonitorWorkArea {
            left: 1920,
            top: 0,
            right: 5760,
            bottom: 2100,
            scale_factor: 1.5,
            is_primary: false,
        };
        let (_, pos_b, dpi_b) = resolve_window_rect(
            Some((2400.0, 150.0)),
            (1440.0, 900.0),
            &[primary_1080, right_4k],
        );
        let (bx, by) = pos_b.expect("pos_b");
        assert!((bx - 2400.0).abs() < 0.5);
        assert!((by - 150.0).abs() < 0.5);
        assert!((dpi_b - 1.5).abs() < 0.01);

        // Case C: Primary 4K @ 150% (0..3840) + left 1080p @ 100% (-1920..0)
        // Window at phys_x=-1600, phys_y=100 saved in primary_dpi-logical: (-1600/1.5, 100/1.5).
        let left_1080 = MonitorWorkArea {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
            scale_factor: 1.0,
            is_primary: false,
        };
        let (_, pos_c, dpi_c) = resolve_window_rect(
            Some((-1600.0 / 1.5, 80.0 / 1.5)),
            (1440.0, 900.0),
            &[primary_4k, left_1080],
        );
        let (cx, cy) = pos_c.expect("pos_c");
        assert!((cx * 1.5 - -1600.0).abs() < 0.5);
        assert!((cy * 1.5 - 80.0).abs() < 0.5);
        assert!((dpi_c - 1.0).abs() < 0.01);
    }

    #[test]
    fn mutex_classifier_treats_access_denied_as_already_running() {
        use super::{
            MutexAcquireOutcome, WIN_ERROR_ACCESS_DENIED, WIN_ERROR_ALREADY_EXISTS,
            classify_mutex_acquire,
        };
        // Cross-UAC: elevated instance owns mutex, unelevated CreateMutexW returns NULL + ERROR_ACCESS_DENIED.
        assert_eq!(
            classify_mutex_acquire(0, WIN_ERROR_ACCESS_DENIED),
            MutexAcquireOutcome::AlreadyRunning
        );
        // Same-integrity duplicate: CreateMutexW returns handle + ERROR_ALREADY_EXISTS.
        assert_eq!(
            classify_mutex_acquire(123, WIN_ERROR_ALREADY_EXISTS),
            MutexAcquireOutcome::AlreadyRunning
        );
        // Fresh primary launch.
        assert_eq!(classify_mutex_acquire(123, 0), MutexAcquireOutcome::Primary);
        // Non-permission failure still fails open so users are never locked out.
        assert_eq!(
            classify_mutex_acquire(0, 2),
            MutexAcquireOutcome::FailedAllowPrimary
        );
    }

    #[test]
    fn window_size_clamps_to_monitor_work_area_across_dpi_tiers() {
        use super::{MonitorWorkArea, clamp_window_size_to_work_area};

        // 1920x1040 work area @ 125% Windows DPI (1536x832 logical)
        let fhd_125 = MonitorWorkArea {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
            scale_factor: 1.25,
            is_primary: true,
        };
        let (w, h) = clamp_window_size_to_work_area((1440.0, 900.0), Some(&fhd_125));
        assert!((w - 1440.0).abs() < 0.01);
        assert!(h <= 832.0 - 56.0 + 0.01);

        // 1920x1040 work area @ 150% Windows DPI (1280x693.3 logical)
        let fhd_150 = MonitorWorkArea {
            scale_factor: 1.50,
            ..fhd_125
        };
        let (w, h) = clamp_window_size_to_work_area((1440.0, 900.0), Some(&fhd_150));
        assert!(w <= 1280.0 - 28.0 + 0.01);
        assert!(h <= 693.4 - 56.0 + 0.5);

        // 1366x728 laptop work area @ 100% DPI
        let hd_100 = MonitorWorkArea {
            left: 0,
            top: 0,
            right: 1366,
            bottom: 728,
            scale_factor: 1.0,
            is_primary: true,
        };
        let (w, h) = clamp_window_size_to_work_area((1440.0, 900.0), Some(&hd_100));
        assert!(w <= 1366.0 - 28.0 + 0.01);
        assert!(h <= 728.0 - 56.0 + 0.01);

        // 4K work area @ 150% DPI (2560x1400 logical) keeps 1440x900 untouched
        let uhd_150 = MonitorWorkArea {
            left: 0,
            top: 0,
            right: 3840,
            bottom: 2100,
            scale_factor: 1.50,
            is_primary: true,
        };
        let (w, h) = clamp_window_size_to_work_area((1440.0, 900.0), Some(&uhd_150));
        assert!((w - 1440.0).abs() < 0.01);
        assert!((h - 900.0).abs() < 0.01);
    }

    #[test]
    fn resolve_window_rect_recenters_offscreen_and_keeps_valid_secondary_monitor() {
        use super::{MonitorWorkArea, resolve_window_rect};

        let primary = MonitorWorkArea {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
            scale_factor: 1.0,
            is_primary: true,
        };
        let right_secondary = MonitorWorkArea {
            left: 1920,
            top: 0,
            right: 3840,
            bottom: 1040,
            scale_factor: 1.0,
            is_primary: false,
        };
        let left_secondary = MonitorWorkArea {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
            scale_factor: 1.0,
            is_primary: false,
        };

        // Saved on a disconnected right monitor -> recenters cleanly on primary
        let (sz, pos, dpi) =
            resolve_window_rect(Some((2300.0, 120.0)), (1440.0, 900.0), &[primary]);
        assert!((dpi - 1.0).abs() < 0.01);
        assert!(sz.0 <= 1920.0 && sz.1 <= 1040.0);
        let (x, y) = pos.expect("recentered position");
        assert!((0.0..1920.0).contains(&x), "x={x} should lie inside primary");
        assert!((0.0..1040.0).contains(&y), "y={y} should lie inside primary");

        // Connected right monitor -> preserves in-bounds saved position (y=80 keeps 900+56 outer frame <= 1040)
        let (_, pos_right, _) = resolve_window_rect(
            Some((2100.0, 80.0)),
            (1440.0, 900.0),
            &[primary, right_secondary],
        );
        assert_eq!(pos_right, Some((2100.0, 80.0)));

        // Connected left monitor (negative coordinates) -> preserves saved position
        let (_, pos_left, _) = resolve_window_rect(
            Some((-1700.0, 80.0)),
            (1440.0, 900.0),
            &[primary, left_secondary],
        );
        assert_eq!(pos_left, Some((-1700.0, 80.0)));
    }

    #[test]
    fn resolve_window_rect_accounts_for_outer_frame_margins_above_taskbar() {
        use super::{
            FRAME_MARGIN_LOGICAL_H, FRAME_MARGIN_LOGICAL_W, MonitorWorkArea, resolve_window_rect,
        };

        let primary = MonitorWorkArea {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
            scale_factor: 1.0,
            is_primary: true,
        };
        // Request a position flush against (1920 - 1440, 1040 - 900) = (480, 140), which would
        // push the outer Win32 titlebar/border frame underneath the taskbar without margins.
        let ((w, h), pos, _) =
            resolve_window_rect(Some((480.0, 140.0)), (1440.0, 900.0), &[primary]);
        let (x, y) = pos.expect("clamped position");
        assert!(
            x + w + FRAME_MARGIN_LOGICAL_W <= 1920.0 + 0.01,
            "outer right {} exceeded work area 1920",
            x + w + FRAME_MARGIN_LOGICAL_W
        );
        assert!(
            y + h + FRAME_MARGIN_LOGICAL_H <= 1040.0 + 0.01,
            "outer bottom {} exceeded work area 1040",
            y + h + FRAME_MARGIN_LOGICAL_H
        );
    }

    #[test]
    fn dxgi_hardware_adapter_filter_rejects_remote_software_and_warp() {
        use super::{
            DXGI_ADAPTER_FLAG_REMOTE, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_VENDOR_MICROSOFT,
            is_hardware_adapter_desc,
        };
        assert!(is_hardware_adapter_desc(0x10DE, 0)); // NVIDIA
        assert!(is_hardware_adapter_desc(0x1002, 0)); // AMD
        assert!(is_hardware_adapter_desc(0x8086, 0)); // Intel
        assert!(!is_hardware_adapter_desc(0x10DE, DXGI_ADAPTER_FLAG_REMOTE));
        assert!(!is_hardware_adapter_desc(0x10DE, DXGI_ADAPTER_FLAG_SOFTWARE));
        assert!(!is_hardware_adapter_desc(
            0x10DE,
            DXGI_ADAPTER_FLAG_REMOTE | DXGI_ADAPTER_FLAG_SOFTWARE
        ));
        assert!(!is_hardware_adapter_desc(DXGI_VENDOR_MICROSOFT, 0));
    }

    #[test]
    fn monitor_for_window_pos_picks_active_secondary_monitor() {
        use super::MonitorWorkArea;
        let primary = MonitorWorkArea {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
            scale_factor: 1.0,
            is_primary: true,
        };
        let secondary = MonitorWorkArea {
            left: 1920,
            top: 0,
            right: 3200,
            bottom: 720,
            scale_factor: 1.0,
            is_primary: false,
        };
        let monitors = [primary, secondary];
        let hit = super::monitor_for_window_pos(Some((2100.0, 80.0)), (1440.0, 900.0), &monitors)
            .expect("secondary monitor");
        assert_eq!(hit.left, 1920);
        let fallback =
            super::monitor_for_window_pos(Some((9000.0, 80.0)), (1440.0, 900.0), &monitors)
                .expect("primary fallback");
        assert!(fallback.is_primary);
    }

    #[cfg(windows)]
    #[test]
    fn wide_string_encode_and_decode_roundtrip() {
        let encoded = super::imp::to_wide_null(r"C:\Users\demo\backup.json");
        assert_eq!(encoded.last(), Some(&0));
        let mut buf = encoded;
        buf.extend_from_slice(&[0u16; 16]);
        assert_eq!(
            super::imp::decode_wide_null(&buf).as_deref(),
            Some(r"C:\Users\demo\backup.json")
        );
        assert_eq!(super::imp::decode_wide_null(&[0u16; 8]), None);
    }

    #[cfg(windows)]
    #[test]
    fn single_instance_names_scope_non_default_desktops() {
        for name in [None, Some(""), Some("Default"), Some("default")] {
            let (m, e) = super::imp::single_instance_object_names(name);
            assert_eq!(m, "Local\\AirglowSingleInstanceMutex");
            assert_eq!(e, "Local\\AirglowShowWindowEvent");
        }
        let (m, e) = super::imp::single_instance_object_names(Some("exebox-ABC/123"));
        assert_eq!(m, "Local\\AirglowSingleInstanceMutex_exebox-ABC_123");
        assert_eq!(e, "Local\\AirglowShowWindowEvent_exebox-ABC_123");
        assert!(!m.strip_prefix("Local\\").unwrap().contains('\\'));
        assert!(!e.strip_prefix("Local\\").unwrap().contains('\\'));
    }
}
