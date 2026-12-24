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

/// Optional logical bounds to restore when leaving a docked or floating mode.
#[derive(Clone, Copy, Debug)]
pub struct RestoreBounds {
    pub width: f32,
    pub height: f32,
    pub x: Option<f32>,
    pub y: Option<f32>,
}

#[cfg(target_os = "windows")]
mod win {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::RestoreBounds;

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
    const SWP_FRAMECHANGED: u32 = 0x0020;
    const SWP_SHOWWINDOW: u32 = 0x0040;
    const SWP_NOOWNERZORDER: u32 = 0x0200;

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
        fn IsZoomed(hwnd: *mut c_void) -> i32;
        fn IsIconic(hwnd: *mut c_void) -> i32;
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

    /// Returns `(rc_monitor, rc_work)` for the monitor containing `hwnd`.
    fn monitor_rects(hwnd: *mut c_void) -> Option<(Rect, Rect)> {
        unsafe {
            let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            if hmon.is_null() {
                return None;
            }
            let mut mi = MonitorInfo {
                cb_size: std::mem::size_of::<MonitorInfo>() as u32,
                rc_monitor: Rect::default(),
                rc_work: Rect::default(),
                dw_flags: 0,
            };
            (GetMonitorInfoW(hmon, &mut mi) != 0).then_some((mi.rc_monitor, mi.rc_work))
        }
    }

    fn ensure_restored(hwnd: *mut c_void) {
        unsafe {
            if IsZoomed(hwnd) != 0 || IsIconic(hwnd) != 0 {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
        }
    }

    /// Releases any active Windows AppBar reservation without moving the window.
    pub fn undock_only() {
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
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
    }

    /// Docks `hwnd` to the right or left edge of its monitor via Windows AppBar.
    /// Reuses an existing AppBar registration when switching Left <-> Right so
    /// switching sides is instantaneous and never races with `ABM_REMOVE`.
    pub fn dock(hwnd_raw: usize, right: bool, width_logical: f32, pixels_per_point: f32) -> bool {
        if hwnd_raw == 0 {
            return false;
        }
        let hwnd = hwnd_raw as *mut c_void;
        ensure_restored(hwnd);

        let Some((mon, work)) = monitor_rects(hwnd) else {
            return false;
        };
        // Use full monitor horizontal span (unaffected by our own previous side dock)
        // combined with `work.top..work.bottom` (respects Windows taskbar height).
        let full_w = (mon.right - mon.left).max(400);
        let scale = pixels_per_point.max(1.0);
        let strip_w = ((width_logical * scale).round() as i32).clamp(360, (full_w / 2).max(380));

        let mut target = Rect {
            left: if right { mon.right - strip_w } else { mon.left },
            top: work.top,
            right: if right { mon.right } else { mon.left + strip_w },
            bottom: work.bottom,
        };

        unsafe {
            let mut registered = DOCKED_HWND.load(Ordering::Acquire) == hwnd_raw;
            if !registered {
                // If another HWND was somehow docked, remove it first.
                if DOCKED_HWND.load(Ordering::Acquire) != 0 {
                    undock_only();
                }
                let mut reg = AppBarData {
                    cb_size: std::mem::size_of::<AppBarData>() as u32,
                    hwnd,
                    u_callback_message: 0x0400 + 0x226,
                    u_edge: if right { ABE_RIGHT } else { ABE_LEFT },
                    rc: target,
                    lparam: 0,
                };
                if SHAppBarMessage(ABM_NEW, &mut reg) != 0 {
                    DOCKED_HWND.store(hwnd_raw, Ordering::Release);
                    registered = true;
                } else {
                    log::warn!(
                        "appbar: SHAppBarMessage(ABM_NEW) returned 0; snapping window directly"
                    );
                }
            }

            if registered {
                let mut abd = AppBarData {
                    cb_size: std::mem::size_of::<AppBarData>() as u32,
                    hwnd,
                    u_callback_message: 0x0400 + 0x226,
                    u_edge: if right { ABE_RIGHT } else { ABE_LEFT },
                    rc: target,
                    lparam: 0,
                };
                let _ = SHAppBarMessage(ABM_QUERYPOS, &mut abd);
                if right {
                    abd.rc.left = abd.rc.right - strip_w;
                } else {
                    abd.rc.right = abd.rc.left + strip_w;
                }
                let _ = SHAppBarMessage(ABM_SETPOS, &mut abd);
                if abd.rc.right - abd.rc.left >= 300 && abd.rc.bottom - abd.rc.top >= 300 {
                    target = abd.rc;
                }
            }

            let width = (target.right - target.left).max(340);
            let height = (target.bottom - target.top).max(400);
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST as *mut c_void,
                target.left,
                target.top,
                width,
                height,
                SWP_SHOWWINDOW | SWP_FRAMECHANGED | SWP_NOOWNERZORDER,
            );
            registered
        }
    }

    pub fn float_phone(hwnd_raw: usize, width_logical: f32, pixels_per_point: f32) {
        if hwnd_raw == 0 {
            return;
        }
        undock_only();
        let hwnd = hwnd_raw as *mut c_void;
        ensure_restored(hwnd);

        let Some((mon, work)) = monitor_rects(hwnd) else {
            return;
        };
        let scale = pixels_per_point.max(1.0);
        let mon_w = (mon.right - mon.left).max(400);
        let work_h = (work.bottom - work.top).max(480);
        let w = ((width_logical * scale).round() as i32).clamp(360, (mon_w - 32).max(360));
        let h = ((work_h - (48.0 * scale).round() as i32)
            .clamp(520, (920.0 * scale).round() as i32))
        .min(work_h);
        let margin = (16.0 * scale).round() as i32;
        let x = (mon.right - w - margin).max(mon.left);
        let y = work.top + ((work_h - h) / 2).max(0);
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST as *mut c_void,
                x,
                y,
                w,
                h,
                SWP_SHOWWINDOW | SWP_FRAMECHANGED | SWP_NOOWNERZORDER,
            );
        }
    }

    pub fn undock_and_restore(
        hwnd_raw: usize,
        restore: Option<RestoreBounds>,
        pixels_per_point: f32,
    ) {
        undock_only();
        if hwnd_raw == 0 {
            return;
        }
        let hwnd = hwnd_raw as *mut c_void;
        ensure_restored(hwnd);

        let Some((mon, work)) = monitor_rects(hwnd) else {
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    HWND_NOTOPMOST as *mut c_void,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER,
                );
            }
            return;
        };
        let scale = pixels_per_point.max(1.0);
        let full_w = (mon.right - mon.left).max(600);
        let work_h = (work.bottom - work.top).max(480);

        let default_w = ((1120.0 * scale).round() as i32).min(full_w - 48).max(640);
        let default_h = ((740.0 * scale).round() as i32).min(work_h - 48).max(500);

        let (w, h, x, y) = match restore {
            Some(b)
                if b.width >= 520.0
                    && b.height >= 420.0
                    && (b.width * scale) < (full_w as f32 * 0.94) =>
            {
                let w = ((b.width * scale).round() as i32).clamp(560, full_w - 24);
                let h = ((b.height * scale).round() as i32).clamp(440, work_h - 24);
                let cx = mon.left + (full_w - w) / 2;
                let cy = work.top + (work_h - h) / 2;
                let x =
                    b.x.map(|v| (v * scale).round() as i32)
                        .filter(|&v| v >= mon.left && v + w <= mon.right)
                        .unwrap_or(cx);
                let y =
                    b.y.map(|v| (v * scale).round() as i32)
                        .filter(|&v| v >= work.top && v + h <= work.bottom)
                        .unwrap_or(cy);
                (w, h, x, y)
            }
            _ => (
                default_w,
                default_h,
                mon.left + (full_w - default_w) / 2,
                work.top + (work_h - default_h) / 2,
            ),
        };
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                HWND_NOTOPMOST as *mut c_void,
                x,
                y,
                w,
                h,
                SWP_SHOWWINDOW | SWP_FRAMECHANGED | SWP_NOOWNERZORDER,
            );
        }
    }

    pub fn is_currently_docked() -> bool {
        DOCKED_HWND.load(Ordering::Acquire) != 0
    }
}

/// Docks `hwnd` to the right (`right = true`) or left edge of its monitor via Windows AppBar.
#[cfg(target_os = "windows")]
pub fn dock(hwnd: usize, right: bool, width_logical: f32, pixels_per_point: f32) -> bool {
    win::dock(hwnd, right, width_logical, pixels_per_point)
}

#[cfg(not(target_os = "windows"))]
pub fn dock(_hwnd: usize, _right: bool, _width_logical: f32, _pixels_per_point: f32) -> bool {
    false
}

/// Switches `hwnd` to a floating Always-on-Top phone-sized window (releasing any AppBar first).
#[cfg(target_os = "windows")]
pub fn float_phone(hwnd: usize, width_logical: f32, pixels_per_point: f32) {
    win::float_phone(hwnd, width_logical, pixels_per_point);
}

#[cfg(not(target_os = "windows"))]
pub fn float_phone(_hwnd: usize, _width_logical: f32, _pixels_per_point: f32) {}

/// Releases any active Windows AppBar reservation and restores normal window bounds.
#[cfg(target_os = "windows")]
pub fn undock_and_restore(hwnd: usize, restore: Option<RestoreBounds>, pixels_per_point: f32) {
    win::undock_and_restore(hwnd, restore, pixels_per_point);
}

#[cfg(not(target_os = "windows"))]
pub fn undock_and_restore(_hwnd: usize, _restore: Option<RestoreBounds>, _pixels_per_point: f32) {}

/// Releases any active AppBar reservation without moving the window.
#[cfg(target_os = "windows")]
pub fn undock() {
    win::undock_only();
}

#[cfg(not(target_os = "windows"))]
pub fn undock() {}

/// Synchronous AppBar release for process shutdown (`on_exit`).
#[cfg(target_os = "windows")]
pub fn undock_sync() {
    win::undock_only();
}

#[cfg(not(target_os = "windows"))]
pub fn undock_sync() {}

/// Whether a Windows AppBar reservation is currently active.
#[cfg(target_os = "windows")]
pub fn is_currently_docked() -> bool {
    win::is_currently_docked()
}

#[cfg(not(target_os = "windows"))]
pub fn is_currently_docked() -> bool {
    false
}
