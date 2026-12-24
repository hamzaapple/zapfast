//! Native OS file drag-and-drop out of ZapFast to external apps (Desktop,
//! Explorer, browsers, editors, other messengers).
//!
//! On Windows, `DoDragDrop` runs a modal Win32 message loop. Calling it on
//! winit's main thread while `egui` is inside `RedrawRequested` would re-enter
//! winit's `EventLoopRunner` on `WM_PAINT` and panic. Instead we run the OLE
//! drag session on a short-lived STA thread attached to the UI thread's input
//! queue (`AttachThreadInput`), keeping the window responsive and panic-free.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

static DRAG_ACTIVE: AtomicBool = AtomicBool::new(false);
static LAST_DRAG: OnceLock<Mutex<Option<(PathBuf, Instant)>>> = OnceLock::new();

fn last_drag() -> &'static Mutex<Option<(PathBuf, Instant)>> {
    LAST_DRAG.get_or_init(|| Mutex::new(None))
}

/// Whether ZapFast is currently running an outbound file drag session.
pub fn is_own_drag_active() -> bool {
    DRAG_ACTIVE.load(Ordering::Acquire)
}

/// Whether `path` matches a file ZapFast is currently dragging out (or just
/// finished dragging within the last 1.5 s), so releasing inside the window
/// never accidentally re-attaches the file into the chat.
pub fn is_own_drag_path(path: &Path) -> bool {
    if is_own_drag_active() {
        return true;
    }
    let guard = last_drag().lock().unwrap_or_else(|e| e.into_inner());
    let Some((staged, at)) = guard.as_ref() else {
        return false;
    };
    if at.elapsed() > Duration::from_millis(1500) {
        return false;
    }
    paths_match(staged, path)
}

fn paths_match(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        strip_verbatim_prefix(a)
            .to_string_lossy()
            .eq_ignore_ascii_case(&strip_verbatim_prefix(b).to_string_lossy())
    } else {
        a == b
    }
}

/// Strips Windows `\\?\` verbatim path prefix because `ILCreateFromPathW`
/// requires standard Win32 paths.
fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

/// Sanitizes an arbitrary attachment display name into a valid filename.
fn sanitize_filename(name: &str) -> Option<String> {
    let leaf = name.rsplit(['/', '\\']).next().unwrap_or(name).trim();
    if leaf.is_empty() {
        return None;
    }
    let mut clean = String::with_capacity(leaf.len());
    for ch in leaf.chars() {
        if matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || ch.is_control() {
            clean.push('_');
        } else {
            clean.push(ch);
        }
    }
    let trimmed = clean.trim_matches(|c: char| c == ' ' || c == '.');
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn short_hash(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Prepares the file path to hand to the OS drag-and-drop shell. When
/// `display_name` is provided (e.g. a document's original filename), hardlinks
/// (or copies) into a per-file temp subfolder so the dropped file lands with
/// its exact clean original filename.
fn stage_drag_file(source: &Path, display_name: Option<&str>) -> Option<PathBuf> {
    if !source.is_file() {
        return None;
    }
    let abs = std::fs::canonicalize(source).unwrap_or_else(|_| source.to_path_buf());
    let abs = strip_verbatim_prefix(&abs);
    let Some(mut clean_name) = display_name.and_then(sanitize_filename) else {
        return Some(abs);
    };
    // Keep the cached file's extension if the display name did not carry one.
    if Path::new(&clean_name).extension().is_none()
        && let Some(ext) = abs.extension().and_then(|e| e.to_str())
        && !ext.is_empty()
    {
        clean_name.push('.');
        clean_name.push_str(ext);
    }
    let root = std::env::temp_dir().join("zapfast-drag");
    let bucket = root.join(short_hash(abs.to_string_lossy().as_bytes()));
    if std::fs::create_dir_all(&bucket).is_err() {
        return Some(abs);
    }
    let staged = bucket.join(&clean_name);
    if staged.exists() {
        let _ = std::fs::remove_file(&staged);
    }
    if std::fs::hard_link(&abs, &staged).is_ok() || std::fs::copy(&abs, &staged).is_ok() {
        Some(strip_verbatim_prefix(&staged))
    } else {
        Some(abs)
    }
}

/// Starts a native OS file drag operation for `path`.
///
/// Must be called from the UI thread right when the user begins dragging an
/// attachment with the primary mouse button.
#[cfg(target_os = "windows")]
pub fn start_file_drag(ctx: &egui::Context, path: &Path, display_name: Option<&str>) {
    if DRAG_ACTIVE
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let Some(drag_path) = stage_drag_file(path, display_name) else {
        DRAG_ACTIVE.store(false, Ordering::Release);
        return;
    };
    {
        let mut guard = last_drag().lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some((drag_path.clone(), Instant::now()));
    }
    let ui_tid = unsafe { win::GetCurrentThreadId() };
    let hwnd = unsafe {
        let active = win::GetActiveWindow();
        let target = if active.is_null() {
            win::GetForegroundWindow()
        } else {
            active
        };
        win::ReleaseCapture();
        target as usize
    };
    let ctx = ctx.clone();
    let spawned = std::thread::Builder::new()
        .name("zapfast-drag-out".to_owned())
        .spawn(move || {
            win::run_drag_thread(&drag_path, ui_tid, hwnd);
            {
                let mut guard = last_drag().lock().unwrap_or_else(|e| e.into_inner());
                *guard = Some((drag_path, Instant::now()));
            }
            DRAG_ACTIVE.store(false, Ordering::Release);
            ctx.request_repaint();
        });
    if spawned.is_err() {
        DRAG_ACTIVE.store(false, Ordering::Release);
    }
}

#[cfg(not(target_os = "windows"))]
pub fn start_file_drag(_ctx: &egui::Context, _path: &Path, _display_name: Option<&str>) {}

#[cfg(target_os = "windows")]
mod win {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[repr(C)]
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    const IID_IUNKNOWN: Guid = Guid {
        data1: 0x0000_0000,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    const IID_IDROPSOURCE: Guid = Guid {
        data1: 0x0000_0121,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    const IID_IDATAOBJECT: Guid = Guid {
        data1: 0x0000_010E,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };

    const S_OK: i32 = 0;
    const E_NOINTERFACE: i32 = 0x8000_4002_u32 as i32;
    const E_POINTER: i32 = 0x8000_4003_u32 as i32;
    const DRAGDROP_S_DROP: i32 = 0x0004_0100;
    const DRAGDROP_S_CANCEL: i32 = 0x0004_0101;
    const DRAGDROP_S_USEDEFAULTCURSORS: i32 = 0x0004_0102;
    const DROPEFFECT_COPY: u32 = 1;
    const MK_LBUTTON: u32 = 0x0001;
    const MK_RBUTTON: u32 = 0x0002;
    const VK_LBUTTON: i32 = 0x01;
    const WM_LBUTTONUP: u32 = 0x0202;
    const PM_NOREMOVE: u32 = 0x0000;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct Msg {
        hwnd: *mut c_void,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        pt: Point,
        lprivate: u32,
    }

    #[repr(C)]
    struct IUnknownVtbl {
        query_interface:
            unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
    }

    #[repr(C)]
    struct IUnknown {
        vtbl: *const IUnknownVtbl,
    }

    #[repr(C)]
    struct IDropSourceVtbl {
        query_interface:
            unsafe extern "system" fn(*mut DropSource, *const Guid, *mut *mut c_void) -> i32,
        add_ref: unsafe extern "system" fn(*mut DropSource) -> u32,
        release: unsafe extern "system" fn(*mut DropSource) -> u32,
        query_continue_drag: unsafe extern "system" fn(*mut DropSource, i32, u32) -> i32,
        give_feedback: unsafe extern "system" fn(*mut DropSource, u32) -> i32,
    }

    #[repr(C)]
    struct DropSource {
        vtbl: *const IDropSourceVtbl,
        refs: AtomicU32,
    }

    static DROP_SOURCE_VTBL: IDropSourceVtbl = IDropSourceVtbl {
        query_interface: ds_query_interface,
        add_ref: ds_add_ref,
        release: ds_release,
        query_continue_drag: ds_query_continue_drag,
        give_feedback: ds_give_feedback,
    };

    unsafe extern "system" fn ds_query_interface(
        this: *mut DropSource,
        riid: *const Guid,
        ppv: *mut *mut c_void,
    ) -> i32 {
        if ppv.is_null() {
            return E_POINTER;
        }
        unsafe {
            *ppv = ptr::null_mut();
            if riid.is_null() {
                return E_NOINTERFACE;
            }
            let iid = *riid;
            if iid == IID_IUNKNOWN || iid == IID_IDROPSOURCE {
                (*this).refs.fetch_add(1, Ordering::Relaxed);
                *ppv = this as *mut c_void;
                S_OK
            } else {
                E_NOINTERFACE
            }
        }
    }

    unsafe extern "system" fn ds_add_ref(this: *mut DropSource) -> u32 {
        unsafe { (*this).refs.fetch_add(1, Ordering::Relaxed) + 1 }
    }

    unsafe extern "system" fn ds_release(this: *mut DropSource) -> u32 {
        unsafe {
            let prev = (*this).refs.fetch_sub(1, Ordering::AcqRel);
            let remaining = prev.saturating_sub(1);
            if remaining == 0 {
                drop(Box::from_raw(this));
            }
            remaining
        }
    }

    unsafe extern "system" fn ds_query_continue_drag(
        _this: *mut DropSource,
        f_escape_pressed: i32,
        grf_key_state: u32,
    ) -> i32 {
        if f_escape_pressed != 0 || (grf_key_state & MK_RBUTTON) != 0 {
            DRAGDROP_S_CANCEL
        } else if (grf_key_state & MK_LBUTTON) == 0 {
            DRAGDROP_S_DROP
        } else {
            S_OK
        }
    }

    unsafe extern "system" fn ds_give_feedback(_this: *mut DropSource, _dw_effect: u32) -> i32 {
        DRAGDROP_S_USEDEFAULTCURSORS
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub(super) fn GetCurrentThreadId() -> u32;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        pub(super) fn GetActiveWindow() -> *mut c_void;
        pub(super) fn GetForegroundWindow() -> *mut c_void;
        pub(super) fn ReleaseCapture() -> i32;
        fn AttachThreadInput(id_attach: u32, id_attach_to: u32, f_attach: i32) -> i32;
        fn GetAsyncKeyState(vkey: i32) -> i16;
        fn PeekMessageW(
            lp_msg: *mut Msg,
            hwnd: *mut c_void,
            w_msg_filter_min: u32,
            w_msg_filter_max: u32,
            w_remove_msg: u32,
        ) -> i32;
        fn PostMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> i32;
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn OleInitialize(pv_reserved: *mut c_void) -> i32;
        fn OleUninitialize();
        fn DoDragDrop(
            p_data_obj: *mut c_void,
            p_drop_source: *mut c_void,
            dw_ok_effects: u32,
            pdw_effect: *mut u32,
        ) -> i32;
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ILCreateFromPathW(psz_path: *const u16) -> *mut c_void;
        fn ILFindLastID(pidl: *const c_void) -> *const c_void;
        fn ILClone(pidl: *const c_void) -> *mut c_void;
        fn ILRemoveLastID(pidl: *mut c_void) -> i32;
        fn ILFree(pidl: *mut c_void);
        fn SHCreateDataObject(
            pidl_folder: *const c_void,
            cidl: u32,
            apidl: *const *const c_void,
            pdt_inner: *mut c_void,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> i32;
    }

    unsafe fn release_com(obj: *mut c_void) {
        if !obj.is_null() {
            unsafe {
                let unk = obj as *mut IUnknown;
                ((*(*unk).vtbl).release)(obj);
            }
        }
    }

    pub(super) fn run_drag_thread(path: &Path, ui_tid: u32, hwnd: usize) {
        unsafe {
            // Abort immediately if the user already released the left mouse button.
            if (GetAsyncKeyState(VK_LBUTTON) as u16 & 0x8000) == 0 {
                return;
            }
            let ole_hr = OleInitialize(ptr::null_mut());
            if ole_hr < 0 {
                log::debug!("drag_out: OleInitialize failed ({ole_hr:#x})");
                return;
            }

            // Ensure this thread owns a Win32 message queue before attaching input.
            let mut msg = std::mem::zeroed::<Msg>();
            let _ = PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_NOREMOVE);
            let bg_tid = GetCurrentThreadId();
            let attached =
                ui_tid != 0 && bg_tid != ui_tid && AttachThreadInput(bg_tid, ui_tid, 1) != 0;

            let wide: Vec<u16> = path
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let full_pidl = ILCreateFromPathW(wide.as_ptr());
            if !full_pidl.is_null() {
                let last_id = ILFindLastID(full_pidl);
                let child_pidl = if last_id.is_null() {
                    ptr::null_mut()
                } else {
                    ILClone(last_id)
                };
                if !child_pidl.is_null() && ILRemoveLastID(full_pidl) != 0 {
                    let mut data_obj: *mut c_void = ptr::null_mut();
                    let child_const: *const c_void = child_pidl as *const c_void;
                    let hr = SHCreateDataObject(
                        full_pidl as *const c_void,
                        1,
                        &child_const,
                        ptr::null_mut(),
                        &IID_IDATAOBJECT,
                        &mut data_obj,
                    );
                    if hr >= 0 && !data_obj.is_null() {
                        let drop_source = Box::into_raw(Box::new(DropSource {
                            vtbl: &DROP_SOURCE_VTBL,
                            refs: AtomicU32::new(1),
                        }));
                        let mut effect: u32 = 0;
                        let _ = DoDragDrop(
                            data_obj,
                            drop_source as *mut c_void,
                            DROPEFFECT_COPY,
                            &mut effect,
                        );
                        ds_release(drop_source);
                        release_com(data_obj);
                    } else {
                        log::debug!("drag_out: SHCreateDataObject failed ({hr:#x})");
                    }
                }
                if !child_pidl.is_null() {
                    ILFree(child_pidl);
                }
                ILFree(full_pidl);
            }

            if attached {
                let _ = AttachThreadInput(bg_tid, ui_tid, 0);
            }
            OleUninitialize();

            // Notify ZapFast's window that the left mouse button is up so egui
            // and SelectionLeash never remain stuck in a held-button state.
            if hwnd != 0 {
                let outside = ((-1_i16 as u16) as isize) | (((-1_i16 as u16) as isize) << 16);
                let _ = PostMessageW(hwnd as *mut c_void, WM_LBUTTONUP, 0, outside);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_windows_filenames() {
        assert_eq!(
            sanitize_filename("Associative, Direct Mapping & Hex Splitting.pdf").as_deref(),
            Some("Associative, Direct Mapping & Hex Splitting.pdf")
        );
        assert_eq!(
            sanitize_filename(r"dir/sub\bad:name*?.pdf").as_deref(),
            Some("bad_name__.pdf")
        );
        assert_eq!(sanitize_filename("   ...  "), None);
    }

    #[test]
    fn strips_verbatim_prefix() {
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\?\C:\Users\test\file.pdf")),
            PathBuf::from(r"C:\Users\test\file.pdf")
        );
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\?\UNC\server\share\file.pdf")),
            PathBuf::from(r"\\server\share\file.pdf")
        );
    }

    #[test]
    fn stages_with_clean_display_name() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("cached_opaque_hash.pdf");
        std::fs::write(&src, b"%PDF-1.4 test").unwrap();
        let staged = stage_drag_file(&src, Some("Lecture 1: Cache & Hex.pdf")).unwrap();
        assert_eq!(
            staged.file_name().and_then(|n| n.to_str()),
            Some("Lecture 1_ Cache & Hex.pdf")
        );
        assert_eq!(std::fs::read(&staged).unwrap(), b"%PDF-1.4 test");
    }
}
