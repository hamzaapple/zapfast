//! Windows AppBar split-screen docking (`SHAppBarMessage`) so ZapFast can
//! reserve a phone-width strip on the right or left edge of the monitor while
//! every other maximized window (Telegram, Chrome, VS Code, Explorer, etc.)
//! automatically snaps beside it without overlapping.

/// Window layout mode for the main ZapFast window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WindowDockMode {
    /// Normal resizable/maximizable desktop window.
    #[default]
    Normal,
    /// Reserved Windows AppBar docked to the right edge (split screen).
    DockedRight,
    /// Reserved Windows AppBar docked to the left edge (split screen).
    DockedLeft,
    /// Compact phone-sized floating Always-on-Top window (does not shrink work area).
    PinnedFloat,
}

impl WindowDockMode {
    /// Whether this mode reserves screen space via Windows AppBar.
    pub fn is_docked(self) -> bool {
        matches!(self, Self::DockedRight | Self::DockedLeft)
    }

    /// Whether any special dock or pin mode is active.
    pub fn is_active(self) -> bool {
        self != Self::Normal
    }
}

#[cfg(target_os = "windows")]
mod win {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static DOCKED_HWND: AtomicUsize = AtomicUsize::new(0);

    const ABM_NEW: u32 = 0x0000_0000;
    const ABM_REMOVE: u32 = 0x0000_0001;
    const ABM_QUERYPOS: u32 = 0x0000_0002;
    const ABM_SETPOS: u32 = 0x0000_0003;

    const ABE_LEFT: u32 = 0;
    const ABE_RIGHT: u32 = 2;

    const MONITOR_DEFAULTTONEAREST: u32 = 2;
    const SW_RESTORE: i32 = 9;

    const HWND_TOPMOST: isize = -1;
    const HWND_NOTOPMOST: isize = -2;
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const SWP_SHOWWINDOW: u32 = 0x0040;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    struct AppBarData {
        cb_size: u32,
        hwnd: *mut c_void,
        u_callback_message: u32,
        u_edge: u32,
        rc: Rect,
        lparam: isize,
    }

    #[cfg(target_pointer_width = "64")]
    const _: () = assert!(std::mem::size_of::<AppBarData>() == 48);

    #[repr(C)]
    struct MonitorInfo {
        cb_size: u32,
        rc_monitor: Rect,
        rc_work: Rect,
        dw_flags: u32,
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHAppBarMessage(dw_message: u32, p_data: *mut AppBarData) -> usize;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn MonitorFromWindow(hwnd: *mut c_void, dw_flags: u32) -> *mut c_void;
        fn GetMonitorInfoW(hmonitor: *mut c_void, lpmi: *mut MonitorInfo) -> i32;
        fn ShowWindow(hwnd: *mut c_void, n_cmd_show: i32) -> i32;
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

    pub fn dock(hwnd_raw: usize, right: bool, width_logical: f32, pixels_per_point: f32) -> bool {
        if hwnd_raw == 0 {
            return false;
        }
        // Release any existing reservation first so rc_work reflects the full monitor.
        undock();

        let hwnd = hwnd_raw as *mut c_void;
        unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            if hmon.is_null() {
                return false;
            }
            let mut mi = MonitorInfo {
                cb_size: std::mem::size_of::<MonitorInfo>() as u32,
                rc_monitor: Rect::default(),
                rc_work: Rect::default(),
                dw_flags: 0,
            };
            if GetMonitorInfoW(hmon, &mut mi) == 0 {
                return false;
            }
            let work_w = (mi.rc_work.right - mi.rc_work.left).max(400);
            let scale = pixels_per_point.max(1.0);
            let strip_w =
                ((width_logical * scale).round() as i32).clamp(340, (work_w / 2).max(360));

            let mut abd = AppBarData {
                cb_size: std::mem::size_of::<AppBarData>() as u32,
                hwnd,
                u_callback_message: 0x0400 + 0x226,
                u_edge: if right { ABE_RIGHT } else { ABE_LEFT },
                rc: mi.rc_work,
                lparam: 0,
            };
            if SHAppBarMessage(ABM_NEW, &mut abd) == 0 {
                log::warn!("appbar: SHAppBarMessage(ABM_NEW) failed");
                return false;
            }
            if right {
                abd.rc.left = abd.rc.right - strip_w;
            } else {
                abd.rc.right = abd.rc.left + strip_w;
            }
            let _ = SHAppBarMessage(ABM_QUERYPOS, &mut abd);
            if right {
                abd.rc.left = abd.rc.right - strip_w;
            } else {
                abd.rc.right = abd.rc.left + strip_w;
            }
            let _ = SHAppBarMessage(ABM_SETPOS, &mut abd);

            let width = (abd.rc.right - abd.rc.left).max(320);
            let height = (abd.rc.bottom - abd.rc.top).max(400);
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST as *mut c_void,
                abd.rc.left,
                abd.rc.top,
                width,
                height,
                SWP_SHOWWINDOW,
            );
            DOCKED_HWND.store(hwnd_raw, Ordering::Release);
            true
        }
    }

    pub fn undock() {
        let hwnd_raw = DOCKED_HWND.swap(0, Ordering::AcqRel);
        if hwnd_raw == 0 {
            return;
        }
        let hwnd = hwnd_raw as *mut c_void;
        unsafe {
            let mut abd = AppBarData {
                cb_size: std::mem::size_of::<AppBarData>() as u32,
                hwnd,
                u_callback_message: 0,
                u_edge: 0,
                rc: Rect::default(),
                lparam: 0,
            };
            let _ = SHAppBarMessage(ABM_REMOVE, &mut abd);
            let _ = SetWindowPos(
                hwnd,
                HWND_NOTOPMOST as *mut c_void,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    pub fn is_currently_docked() -> bool {
        DOCKED_HWND.load(Ordering::Acquire) != 0
    }
}

/// Docks the native window `hwnd` to the right (`right = true`) or left edge
/// of its current monitor via Windows AppBar so all other maximized apps
/// resize cleanly beside it.
#[cfg(target_os = "windows")]
pub fn dock(hwnd: usize, right: bool, width_logical: f32, pixels_per_point: f32) -> bool {
    win::dock(hwnd, right, width_logical, pixels_per_point)
}

#[cfg(not(target_os = "windows"))]
pub fn dock(_hwnd: usize, _right: bool, _width_logical: f32, _pixels_per_point: f32) -> bool {
    false
}

/// Releases any active Windows AppBar reservation and restores full desktop work area.
#[cfg(target_os = "windows")]
pub fn undock() {
    win::undock();
}

#[cfg(not(target_os = "windows"))]
pub fn undock() {}

/// Whether a Windows AppBar reservation is currently active.
#[cfg(target_os = "windows")]
pub fn is_currently_docked() -> bool {
    win::is_currently_docked()
}

#[cfg(not(target_os = "windows"))]
pub fn is_currently_docked() -> bool {
    false
}
