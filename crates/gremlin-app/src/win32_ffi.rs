/*
######################################################
||                                                  ||
||  File:       win32_ffi.rs                        ||
||  Abstract:   Centralized Win32 FFI bindings.     ||
||  Date:       12/21/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Single source of truth for Win32 `kernel32` / `user32` ABI structs, constants,
//! and `extern "system"` declarations used across `main`, `clipboard`, and `job_object`.

#![expect(
    clippy::upper_case_acronyms,
    reason = "Win32 FFI structs and constants match Microsoft SDK names."
)]

use std::ffi::c_void;

// ---------------------------------------------------------------------------
// Clipboard, windowing, message loop, and virtual-screen constants
// ---------------------------------------------------------------------------

pub const CF_UNICODETEXT: u32 = 13;

pub const WM_DESTROY: u32 = 0x0002;
pub const WM_CLOSE: u32 = 0x0010;
pub const WM_QUIT: u32 = 0x0012;
pub const WM_NCDESTROY: u32 = 0x0082;
pub const WM_CLIPBOARDUPDATE: u32 = 0x031D;

pub const HWND_MESSAGE: isize = -3;
pub const GWLP_USERDATA: i32 = -21;

pub const SW_RESTORE: i32 = 9;
pub const ASFW_ANY: u32 = u32::MAX;
pub const PM_NOREMOVE: u32 = 0x0000;

pub const SM_XVIRTUALSCREEN: i32 = 76;
pub const SM_YVIRTUALSCREEN: i32 = 77;
pub const SM_CXVIRTUALSCREEN: i32 = 78;
pub const SM_CYVIRTUALSCREEN: i32 = 79;

pub const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
pub const DWMWCP_ROUND: u32 = 2;

// ---------------------------------------------------------------------------
// Hooks and synchronization constants
// ---------------------------------------------------------------------------

pub const WH_MOUSE_LL: i32 = 14;
pub const INFINITE: u32 = 0xFFFF_FFFF;

// ---------------------------------------------------------------------------
// Input synthesis constants
// ---------------------------------------------------------------------------

pub const INPUT_KEYBOARD: u32 = 1;
pub const KEYEVENTF_KEYUP: u32 = 0x0002;

pub const VK_LBUTTON: i32 = 0x01;
pub const VK_RBUTTON: i32 = 0x02;
pub const VK_SHIFT: i32 = 0x10;
pub const VK_CONTROL: u16 = 0x11;
pub const VK_MENU: i32 = 0x12;
pub const VK_V: u16 = 0x56;
pub const VK_LWIN: i32 = 0x5B;
pub const VK_RWIN: i32 = 0x5C;

// ---------------------------------------------------------------------------
// Job Object constants
// ---------------------------------------------------------------------------

pub const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS: u32 = 9;
pub const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;

// ---------------------------------------------------------------------------
// Win32 ABI structs & unions
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct POINT {
    pub x: i32,
    pub y: i32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct MSG {
    pub hwnd: isize,
    pub message: u32,
    pub w_param: usize,
    pub l_param: isize,
    pub time: u32,
    pub pt: POINT,
}

#[repr(C)]
pub struct WNDCLASSEXW {
    pub cb_size: u32,
    pub style: u32,
    pub lpfn_wnd_proc: Option<unsafe extern "system" fn(isize, u32, usize, isize) -> isize>,
    pub cb_cls_extra: i32,
    pub cb_wnd_extra: i32,
    pub h_instance: isize,
    pub h_icon: isize,
    pub h_cursor: isize,
    pub hbr_background: isize,
    pub lpsz_menu_name: *const u16,
    pub lpsz_class_name: *const u16,
    pub h_icon_sm: isize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MOUSEINPUT {
    pub dx: i32,
    pub dy: i32,
    pub mouse_data: u32,
    pub dw_flags: u32,
    pub time: u32,
    pub dw_extra_info: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct KEYBDINPUT {
    pub w_vk: u16,
    pub w_scan: u16,
    pub dw_flags: u32,
    pub time: u32,
    pub dw_extra_info: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union INPUT_UNION {
    pub mi: MOUSEINPUT,
    pub ki: KEYBDINPUT,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct INPUT {
    pub r#type: u32,
    pub u: INPUT_UNION,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct JobObjectBasicLimitInformation {
    pub per_process_user_time_limit: i64,
    pub per_job_user_time_limit: i64,
    pub limit_flags: u32,
    pub minimum_working_set_size: usize,
    pub maximum_working_set_size: usize,
    pub active_process_limit: u32,
    pub affinity: usize,
    pub priority_class: u32,
    pub scheduling_class: u32,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct IoCounters {
    pub read_operation_count: u64,
    pub write_operation_count: u64,
    pub other_operation_count: u64,
    pub read_transfer_count: u64,
    pub write_transfer_count: u64,
    pub other_transfer_count: u64,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct JobObjectExtendedLimitInformation {
    pub basic_limit_information: JobObjectBasicLimitInformation,
    pub io_info: IoCounters,
    pub process_memory_limit: usize,
    pub job_memory_limit: usize,
    pub peak_process_memory_used: usize,
    pub peak_job_memory_used: usize,
}

// ---------------------------------------------------------------------------
// kernel32.dll
// ---------------------------------------------------------------------------

// SAFETY: Signatures match the documented Win32 kernel32.dll C ABI on Windows.
#[link(name = "kernel32")]
unsafe extern "system" {
    pub fn GetCurrentThreadId() -> u32;
    pub fn GetModuleHandleW(lp_module_name: *const u16) -> isize;
    pub fn CreateEventW(
        lp_event_attributes: *const c_void,
        b_manual_reset: i32,
        b_initial_state: i32,
        lp_name: *const u16,
    ) -> isize;
    pub fn SetEvent(h_event: isize) -> i32;
    pub fn WaitForSingleObject(h_handle: isize, dw_milliseconds: u32) -> u32;
    pub fn CloseHandle(h_object: isize) -> i32;
    pub fn CreateJobObjectW(lp_job_attributes: *const c_void, lp_name: *const u16) -> *mut c_void;
    pub fn SetInformationJobObject(
        h_job: *mut c_void,
        job_object_information_class: u32,
        lp_job_object_information: *const c_void,
        cb_job_object_information_length: u32,
    ) -> i32;
    pub fn AssignProcessToJobObject(h_job: *mut c_void, h_process: *mut c_void) -> i32;
}

// ---------------------------------------------------------------------------
// user32.dll
// ---------------------------------------------------------------------------

// SAFETY: Signatures match the documented Win32 user32.dll C ABI on Windows.
#[link(name = "user32")]
unsafe extern "system" {
    pub fn GetClipboardSequenceNumber() -> u32;
    pub fn IsClipboardFormatAvailable(format: u32) -> i32;
    pub fn AddClipboardFormatListener(hwnd: isize) -> i32;
    pub fn RemoveClipboardFormatListener(hwnd: isize) -> i32;

    pub fn IsWindow(hwnd: isize) -> i32;
    pub fn IsIconic(hwnd: isize) -> i32;
    pub fn ShowWindow(hwnd: isize, n_cmd_show: i32) -> i32;
    pub fn GetForegroundWindow() -> isize;
    pub fn SetForegroundWindow(hwnd: isize) -> i32;
    pub fn BringWindowToTop(hwnd: isize) -> i32;
    pub fn SwitchToThisWindow(hwnd: isize, f_alt_tab: i32);
    pub fn AllowSetForegroundWindow(dw_process_id: u32) -> i32;
    pub fn GetWindowThreadProcessId(hwnd: isize, lpdw_process_id: *mut u32) -> u32;
    pub fn AttachThreadInput(id_attach: u32, id_attach_to: u32, f_attach: i32) -> i32;
    pub fn GetSystemMetrics(n_index: i32) -> i32;

    pub fn RegisterClassExW(lpwcx: *const WNDCLASSEXW) -> u16;
    pub fn CreateWindowExW(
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
        lp_param: *const c_void,
    ) -> isize;
    pub fn DestroyWindow(hwnd: isize) -> i32;
    pub fn DefWindowProcW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize;
    pub fn SetWindowLongPtrW(hwnd: isize, n_index: i32, dw_new_long: isize) -> isize;
    pub fn GetWindowLongPtrW(hwnd: isize, n_index: i32) -> isize;

    pub fn GetMessageW(
        lp_msg: *mut MSG,
        hwnd: isize,
        w_msg_filter_min: u32,
        w_msg_filter_max: u32,
    ) -> i32;
    pub fn PeekMessageW(
        lp_msg: *mut MSG,
        hwnd: isize,
        w_msg_filter_min: u32,
        w_msg_filter_max: u32,
        w_remove_msg: u32,
    ) -> i32;
    pub fn TranslateMessage(lp_msg: *const MSG) -> i32;
    pub fn DispatchMessageW(lp_msg: *const MSG) -> isize;
    pub fn PostMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> i32;
    pub fn PostThreadMessageW(id_thread: u32, msg: u32, w_param: usize, l_param: isize) -> i32;
    pub fn PostQuitMessage(n_exit_code: i32);

    pub fn SetWindowsHookExW(
        id_hook: i32,
        lpfn: unsafe extern "system" fn(i32, usize, isize) -> isize,
        h_mod: isize,
        dw_thread_id: u32,
    ) -> isize;
    pub fn UnhookWindowsHookEx(hhk: isize) -> i32;
    pub fn CallNextHookEx(hhk: isize, n_code: i32, w_param: usize, l_param: isize) -> isize;

    pub fn GetAsyncKeyState(v_key: i32) -> i16;
    pub fn SendInput(c_inputs: u32, p_inputs: *const INPUT, cb_size: i32) -> u32;
}

// ---------------------------------------------------------------------------
// comdlg32.dll — Native Open / Save As File Dialogs
// ---------------------------------------------------------------------------

pub const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;
pub const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
pub const OFN_NOCHANGEDIR: u32 = 0x0000_0008;
pub const OFN_OVERWRITEPROMPT: u32 = 0x0000_0002;
pub const OFN_EXPLORER: u32 = 0x0008_0000;

#[repr(C)]
pub struct OPENFILENAMEW {
    pub l_struct_size: u32,
    pub hwnd_owner: isize,
    pub h_instance: isize,
    pub lpstr_filter: *const u16,
    pub lpstr_custom_filter: *mut u16,
    pub n_max_cust_filter: u32,
    pub n_filter_index: u32,
    pub lpstr_file: *mut u16,
    pub n_max_file: u32,
    pub lpstr_file_title: *mut u16,
    pub n_max_file_title: u32,
    pub lpstr_initial_dir: *const u16,
    pub lpstr_title: *const u16,
    pub flags: u32,
    pub n_file_offset: u16,
    pub n_file_extension: u16,
    pub lpstr_def_ext: *const u16,
    pub l_cust_data: isize,
    pub lpfn_hook: isize,
    pub lp_template_name: *const u16,
    pub pv_reserved: *mut c_void,
    pub dw_reserved: u32,
    pub flags_ex: u32,
}

// SAFETY: Signatures match the documented Win32 comdlg32.dll C ABI on Windows.
#[link(name = "comdlg32")]
unsafe extern "system" {
    pub fn GetOpenFileNameW(lpofn: *mut OPENFILENAMEW) -> i32;
    pub fn GetSaveFileNameW(lpofn: *mut OPENFILENAMEW) -> i32;
}

// ---------------------------------------------------------------------------
// dwmapi.dll — Native Windows 11 Rounded Corners for Frameless Tool Windows
// ---------------------------------------------------------------------------

// SAFETY: Signature matches the documented Win32 dwmapi.dll C ABI on Windows.
#[link(name = "dwmapi")]
unsafe extern "system" {
    pub fn DwmSetWindowAttribute(
        hwnd: isize,
        dw_attribute: u32,
        pv_attribute: *const c_void,
        cb_attribute: u32,
    ) -> i32;
}

/// Requests native Windows 11 rounded corners (`DWMWCP_ROUND`) on a frameless top-level window.
/// Harmless no-op on Windows 10 or non-DWM surfaces.
pub fn apply_rounded_corners(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let pref = DWMWCP_ROUND;
    let size = u32::try_from(std::mem::size_of::<u32>()).unwrap_or(4);
    // SAFETY: `pref` is a valid stack-allocated `u32` whose byte length matches `size`, and `hwnd` is non-null.
    let _ = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const pref).cast::<c_void>(),
            size,
        )
    };
}

fn encode_utf16_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn build_text_filter_utf16() -> Vec<u16> {
    let mut out = Vec::new();
    for part in [
        "Text & Markdown (*.txt;*.md;*.markdown;*.rst;*.tex;*.json;*.toml;*.yaml;*.yml;*.html;*.csv)",
        "*.txt;*.md;*.markdown;*.rst;*.tex;*.json;*.toml;*.yaml;*.yml;*.html;*.csv",
        "All Files (*.*)",
        "*.*",
    ] {
        out.extend(part.encode_utf16());
        out.push(0);
    }
    out.push(0);
    out
}

/// Opens a native Windows file-open dialog and returns the selected path, or `None` if cancelled.
#[must_use]
pub fn pick_open_file_dialog(title: &str) -> Option<std::path::PathBuf> {
    let filter = build_text_filter_utf16();
    let title_w = encode_utf16_z(title);
    let mut file_buf = vec![0u16; 4096];
    let struct_size = u32::try_from(std::mem::size_of::<OPENFILENAMEW>()).unwrap_or(0);
    let max_file = u32::try_from(file_buf.len()).unwrap_or(0);
    let mut ofn = OPENFILENAMEW {
        l_struct_size: struct_size,
        hwnd_owner: 0,
        h_instance: 0,
        lpstr_filter: filter.as_ptr(),
        lpstr_custom_filter: std::ptr::null_mut(),
        n_max_cust_filter: 0,
        n_filter_index: 1,
        lpstr_file: file_buf.as_mut_ptr(),
        n_max_file: max_file,
        lpstr_file_title: std::ptr::null_mut(),
        n_max_file_title: 0,
        lpstr_initial_dir: std::ptr::null(),
        lpstr_title: title_w.as_ptr(),
        flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        n_file_offset: 0,
        n_file_extension: 0,
        lpstr_def_ext: std::ptr::null(),
        l_cust_data: 0,
        lpfn_hook: 0,
        lp_template_name: std::ptr::null(),
        pv_reserved: std::ptr::null_mut(),
        dw_reserved: 0,
        flags_ex: 0,
    };
    // SAFETY: `ofn` and all referenced buffers remain valid and pinned on the stack for the duration of the modal dialog call.
    let ok = unsafe { GetOpenFileNameW(&raw mut ofn) };
    if ok == 0 {
        return None;
    }
    let nul = file_buf
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(file_buf.len());
    let path_str = String::from_utf16_lossy(&file_buf[..nul]);
    if path_str.is_empty() {
        None
    } else {
        Some(std::path::PathBuf::from(path_str))
    }
}

/// Opens a native Windows Save As dialog and returns the selected destination path, or `None` if cancelled.
#[must_use]
pub fn pick_save_file_dialog(title: &str, default_name: &str) -> Option<std::path::PathBuf> {
    let filter = build_text_filter_utf16();
    let title_w = encode_utf16_z(title);
    let def_ext = encode_utf16_z("txt");
    let mut file_buf = vec![0u16; 4096];
    for (dst, src) in file_buf.iter_mut().zip(default_name.encode_utf16()) {
        *dst = src;
    }
    let struct_size = u32::try_from(std::mem::size_of::<OPENFILENAMEW>()).unwrap_or(0);
    let max_file = u32::try_from(file_buf.len()).unwrap_or(0);
    let mut ofn = OPENFILENAMEW {
        l_struct_size: struct_size,
        hwnd_owner: 0,
        h_instance: 0,
        lpstr_filter: filter.as_ptr(),
        lpstr_custom_filter: std::ptr::null_mut(),
        n_max_cust_filter: 0,
        n_filter_index: 1,
        lpstr_file: file_buf.as_mut_ptr(),
        n_max_file: max_file,
        lpstr_file_title: std::ptr::null_mut(),
        n_max_file_title: 0,
        lpstr_initial_dir: std::ptr::null(),
        lpstr_title: title_w.as_ptr(),
        flags: OFN_EXPLORER | OFN_PATHMUSTEXIST | OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR,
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
    // SAFETY: `ofn` and all referenced buffers remain valid and pinned on the stack for the duration of the modal dialog call.
    let ok = unsafe { GetSaveFileNameW(&raw mut ofn) };
    if ok == 0 {
        return None;
    }
    let nul = file_buf
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(file_buf.len());
    let path_str = String::from_utf16_lossy(&file_buf[..nul]);
    if path_str.is_empty() {
        None
    } else {
        Some(std::path::PathBuf::from(path_str))
    }
}

#[cfg(all(test, target_pointer_width = "64"))]
mod tests {
    use super::{INPUT, JobObjectExtendedLimitInformation, MSG, OPENFILENAMEW, WNDCLASSEXW};
    use std::mem::size_of;

    #[test]
    fn win32_abi_struct_sizes_match_win64() {
        assert_eq!(size_of::<INPUT>(), 40);
        assert_eq!(size_of::<JobObjectExtendedLimitInformation>(), 144);
        assert_eq!(size_of::<MSG>(), 48);
        assert_eq!(size_of::<WNDCLASSEXW>(), 80);
        assert_eq!(size_of::<OPENFILENAMEW>(), 152);
    }
}
