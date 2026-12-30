// SPDX-License-Identifier: GPL-3.0-or-later
//! Desktop helpers shared by local benchmark and package checks. Every window
//! is scoped to the child process held by the caller. Never close by title alone.

#![cfg(windows)]

use anyhow::{Context, Result, ensure};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    UI::WindowsAndMessaging::{
        EnumWindows, GW_OWNER, GetWindow, GetWindowTextW, GetWindowThreadProcessId,
        IsWindowVisible, PostMessageW, WM_CLOSE,
    },
};

struct Search {
    pid: u32,
    title: Option<Vec<u16>>,
    matches: Vec<HWND>,
}

fn belongs_to(pid: u32, hwnd: HWND) -> bool {
    let mut owner = 0;
    // SAFETY: HWND is an opaque Win32 identifier. The API validates it,
    // and the out pointer is to a live local u32.
    unsafe {
        pid != 0
            && !hwnd.is_null()
            && GetWindowThreadProcessId(hwnd, &mut owner) != 0
            && owner == pid
            && IsWindowVisible(hwnd) != 0
            && GetWindow(hwnd, GW_OWNER).is_null()
    }
}

unsafe extern "system" fn enumerate(hwnd: HWND, param: LPARAM) -> i32 {
    // SAFETY: visible_window passes an exclusive Search reference to this
    // synchronous enumeration and does not access it until enumeration returns.
    let search = unsafe { &mut *(param as *mut Search) };
    if !belongs_to(search.pid, hwnd) {
        return 1;
    }
    if let Some(expected) = &search.title {
        // Include space for a further character so prefixes cannot match a
        // longer title. The checked length includes the NUL terminator.
        let mut text = vec![0; expected.len() + 2];
        // SAFETY: the buffer size passed is in UTF-16 code units.
        let count = unsafe { GetWindowTextW(hwnd, text.as_mut_ptr(), text.len() as i32) };
        if count <= 0 || text.get(..count as usize) != Some(expected.as_slice()) {
            return 1;
        }
    }
    search.matches.push(hwnd);
    1
}

/// Find a single visible unowned top-level window on the current desktop.
/// With a title, match its full UTF-16 text including punctuation and case.
/// Without a title, require the process to have only one qualifying window.
pub fn visible_window(pid: u32, expected_title: Option<&str>) -> Result<Option<HWND>> {
    ensure!(pid != 0, "expected a child process ID");
    let title = expected_title.map(|text| text.encode_utf16().collect::<Vec<_>>());
    if let Some(title) = &title {
        ensure!(
            !title.is_empty() && !title.contains(&0) && title.len() <= (i32::MAX as usize) - 2,
            "invalid window title"
        );
    }
    let mut search = Search {
        pid,
        title,
        matches: Vec::new(),
    };
    // SAFETY: callback uses the pointer only while EnumWindows is active.
    let ok = unsafe { EnumWindows(Some(enumerate), (&mut search as *mut Search) as LPARAM) };
    if ok == 0 {
        return Err(std::io::Error::last_os_error()).context("enumerating desktop windows");
    }
    ensure!(
        search.matches.len() <= 1,
        "ambiguous visible windows for child {pid}"
    );
    Ok(search.matches.pop())
}

/// Recheck ownership immediately before posting WM_CLOSE. The caller retains
/// its child handle until it has observed and checked the process exit.
#[expect(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "HWND is an opaque User32 handle. PostMessageW does not dereference it."
)]
pub fn request_close(pid: u32, hwnd: HWND) -> Result<()> {
    ensure!(
        belongs_to(pid, hwnd),
        "window no longer belongs to child {pid}"
    );
    // SAFETY: the handle is an opaque ID, rechecked above. WM_CLOSE has no
    // pointer arguments. A vanished window is reported by PostMessageW.
    if unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) } == 0 {
        return Err(std::io::Error::last_os_error()).context("requesting child window close");
    }
    Ok(())
}

#[test]
fn no_broadcast_or_unscoped_close() {
    assert!(visible_window(0, None).is_err());
    assert!(request_close(std::process::id(), std::ptr::null_mut()).is_err());
}
