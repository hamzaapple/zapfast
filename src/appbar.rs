//! Windows AppBar split-screen docking (`SHAppBarMessage`) so ZapFast can
//! reserve a phone-width strip on the right or left edge of the monitor while
//! every other maximized window (Telegram, Chrome, VS Code, Explorer, etc.)
//! automatically snaps beside it without overlapping.
//!
//! All `SHAppBarMessage` calls execute on a dedicated serialized worker thread
//! (with `SWP_ASYNCWINDOWPOS` for repositioning) so calling `ABM_NEW` or
//! `ABM_REMOVE` never blocks or re-enters winit's `RedrawRequested` event loop.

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

/// Optional logical bounds `(size_x, size_y, optional_pos_x, optional_pos_y)`
/// to restore when leaving a docked or floating mode.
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
    use std::sync::{OnceLock, mpsc};

    use super::RestoreBounds;

    static DOCKED_HWND: AtomicUsize = AtomicUsize::new(0);
    static WORKER: OnceLock<mpsc::Sender<Op>> = OnceLock::new();

    enum Op {
        Dock {
            hwnd: usize,
            right: bool,
            width_logical: f32,
            scale: f32,
        },
        Float {
            hwnd: usize,
            width_logical: f32,
            scale: f32,
        },
        UndockRestore {
            hwnd: usize,
            restore: Option<RestoreBounds>,
            scale: f32,
        },
        UndockOnly,
    }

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
    const SWP_ASYNCWINDOWPOS: u32 = 0x4000;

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
        fn ShowWindowAsync(hwnd: *mut c_void, n_cmd_show: i32) -> i32;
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

    fn worker() -> &'static mpsc::Sender<Op> {
        WORKER.get_or_init(|| {
            let (tx, rx) = mpsc::channel::<Op>();
            let _ = std::thread::Builder::new()
                .name("zapfast-appbar".into())
                .spawn(move || {
                    while let Ok(op) = rx.recv() {
                        match op {
                            Op::Dock {
                                hwnd,
                                right,
                                width_logical,
                                scale,
                            } => do_dock(hwnd, right, width_logical, scale),
                            Op::Float {
                                hwnd,
                                width_logical,
                                scale,
                            } => do_float(hwnd, width_logical, scale),
                            Op::UndockRestore {
                                hwnd,
                                restore,
                                scale,
                            } => do_undock_restore(hwnd, restore, scale),
                            Op::UndockOnly => do_undock_only(),
                        }
                    }
                });
            tx
        })
    }

    fn monitor_work(hwnd: *mut c_void) -> Option<Rect> {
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
            (GetMonitorInfoW(hmon, &mut mi) != 0).then_some(mi.rc_work)
        }
    }

    fn do_undock_only() {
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
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS,
            );
        }
    }

    fn do_dock(hwnd_raw: usize, right: bool, width_logical: f32, pixels_per_point: f32) {
        if hwnd_raw == 0 {
            return;
        }
        // Release any existing reservation first so rc_work reflects the full monitor.
        do_undock_only();

        let hwnd = hwnd_raw as *mut c_void;
        unsafe {
            let _ = ShowWindowAsync(hwnd, SW_RESTORE);
            let Some(work) = monitor_work(hwnd) else {
                return;
            };
            let work_w = (work.right - work.left).max(400);
            let scale = pixels_per_point.max(1.0);
            let strip_w =
                ((width_logical * scale).round() as i32).clamp(360, (work_w / 2).max(380));

            let mut abd = AppBarData {
                cb_size: std::mem::size_of::<AppBarData>() as u32,
                hwnd,
                u_callback_message: 0x0400 + 0x226,
                u_edge: if right { ABE_RIGHT } else { ABE_LEFT },
                rc: work,
                lparam: 0,
            };
            if SHAppBarMessage(ABM_NEW, &mut abd) == 0 {
                log::warn!("appbar: SHAppBarMessage(ABM_NEW) failed");
                return;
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

            let width = (abd.rc.right - abd.rc.left).max(340);
            let height = (abd.rc.bottom - abd.rc.top).max(400);
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST as *mut c_void,
                abd.rc.left,
                abd.rc.top,
                width,
                height,
                SWP_SHOWWINDOW | SWP_FRAMECHANGED | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS,
            );
            DOCKED_HWND.store(hwnd_raw, Ordering::Release);
        }
    }

    fn do_float(hwnd_raw: usize, width_logical: f32, pixels_per_point: f32) {
        if hwnd_raw == 0 {
            return;
        }
        do_undock_only();
        let hwnd = hwnd_raw as *mut c_void;
        unsafe {
            let _ = ShowWindowAsync(hwnd, SW_RESTORE);
            let Some(work) = monitor_work(hwnd) else {
                return;
            };
            let scale = pixels_per_point.max(1.0);
            let work_w = (work.right - work.left).max(400);
            let work_h = (work.bottom - work.top).max(480);
            let w = ((width_logical * scale).round() as i32).clamp(360, (work_w - 32).max(360));
            let h = ((work_h - (48.0 * scale).round() as i32)
                .clamp(520, (920.0 * scale).round() as i32))
            .min(work_h);
            let margin = (16.0 * scale).round() as i32;
            let x = (work.right - w - margin).max(work.left);
            let y = work.top + ((work_h - h) / 2).max(0);
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST as *mut c_void,
                x,
                y,
                w,
                h,
                SWP_SHOWWINDOW | SWP_FRAMECHANGED | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS,
            );
        }
    }

    fn do_undock_restore(hwnd_raw: usize, restore: Option<RestoreBounds>, pixels_per_point: f32) {
        do_undock_only();
        if hwnd_raw == 0 {
            return;
        }
        let hwnd = hwnd_raw as *mut c_void;
        unsafe {
            let _ = ShowWindowAsync(hwnd, SW_RESTORE);
            let Some(work) = monitor_work(hwnd) else {
                let _ = SetWindowPos(
                    hwnd,
                    HWND_NOTOPMOST as *mut c_void,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS,
                );
                return;
            };
            let scale = pixels_per_point.max(1.0);
            let work_w = (work.right - work.left).max(600);
            let work_h = (work.bottom - work.top).max(480);

            // Pick sensible clamped bounds so we never restore off-screen or full-edge stuck.
            let default_w = ((1120.0 * scale).round() as i32).min(work_w - 40).max(640);
            let default_h = ((740.0 * scale).round() as i32).min(work_h - 40).max(500);
            let (w, h, x, y) = match restore {
                Some(b)
                    if b.width >= 480.0
                        && b.height >= 400.0
                        && (b.width * scale) < (work_w as f32 * 0.94) =>
                {
                    let w = ((b.width * scale).round() as i32).clamp(520, work_w - 24);
                    let h = ((b.height * scale).round() as i32).clamp(440, work_h - 24);
                    let cx = work.left + (work_w - w) / 2;
                    let cy = work.top + (work_h - h) / 2;
                    let x =
                        b.x.map(|v| (v * scale).round() as i32)
                            .filter(|&v| v >= work.left && v + w <= work.right)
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
                    work.left + (work_w - default_w) / 2,
                    work.top + (work_h - default_h) / 2,
                ),
            };
            let _ = SetWindowPos(
                hwnd,
                HWND_NOTOPMOST as *mut c_void,
                x,
                y,
                w,
                h,
                SWP_SHOWWINDOW | SWP_FRAMECHANGED | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS,
            );
        }
    }

    pub fn dock(hwnd: usize, right: bool, width_logical: f32, scale: f32) -> bool {
        if hwnd == 0 {
            return false;
        }
        worker()
            .send(Op::Dock {
                hwnd,
                right,
                width_logical,
                scale,
            })
            .is_ok()
    }

    pub fn float_phone(hwnd: usize, width_logical: f32, scale: f32) {
        if hwnd == 0 {
            return;
        }
        let _ = worker().send(Op::Float {
            hwnd,
            width_logical,
            scale,
        });
    }

    pub fn undock_and_restore(hwnd: usize, restore: Option<RestoreBounds>, scale: f32) {
        let _ = worker().send(Op::UndockRestore {
            hwnd,
            restore,
            scale,
        });
    }

    pub fn undock_async() {
        let _ = worker().send(Op::UndockOnly);
    }

    pub fn undock_sync() {
        do_undock_only();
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

/// Releases any active Windows AppBar reservation and restores normal window bounds asynchronously.
#[cfg(target_os = "windows")]
pub fn undock_and_restore(hwnd: usize, restore: Option<RestoreBounds>, pixels_per_point: f32) {
    win::undock_and_restore(hwnd, restore, pixels_per_point);
}

#[cfg(not(target_os = "windows"))]
pub fn undock_and_restore(_hwnd: usize, _restore: Option<RestoreBounds>, _pixels_per_point: f32) {}

/// Releases any active AppBar reservation without moving the window (used when user maximizes/minimizes).
#[cfg(target_os = "windows")]
pub fn undock() {
    win::undock_async();
}

#[cfg(not(target_os = "windows"))]
pub fn undock() {}

/// Synchronous AppBar release for process shutdown (`on_exit`).
#[cfg(target_os = "windows")]
pub fn undock_sync() {
    win::undock_sync();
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
