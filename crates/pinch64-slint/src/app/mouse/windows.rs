// SPDX-License-Identifier: GPL-3.0-or-later

use super::{Duration, Input, Mutex, Result, thread};
use ::windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::ClientToScreen,
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON, VK_RBUTTON},
        WindowsAndMessaging::*,
    },
};

struct Clip;
impl Drop for Clip {
    fn drop(&mut self) {
        // SAFETY: NULL removes the thread's confinement. No window call is required.
        unsafe {
            let _ = ClipCursor(None);
        }
    }
}

pub(super) fn capture(window: isize, input: &Mutex<Input>) -> Result {
    let hwnd = HWND(window as *mut _);
    // SAFETY: HWND is an opaque OS value. Check foreground ownership each
    // time, use only synchronous calls with stack storage, and release on
    // every exit. No message sent to the UI is needed to handle Escape.
    unsafe {
        if GetSystemMetrics(SM_REMOTESESSION) != 0 {
            return Err("remote desktop".into());
        }
        // Do not treat the key that resumes the game as a new escape.
        while GetAsyncKeyState(i32::from(VK_ESCAPE.0)) < 0 {
            if !input.lock().unwrap().alive() || GetForegroundWindow() != hwnd {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(4));
        }
        let mut clip = None;
        let mut center = None;
        while input.lock().unwrap().alive()
            && GetForegroundWindow() == hwnd
            && GetSystemMetrics(SM_MOUSEPRESENT) != 0
            && GetAsyncKeyState(i32::from(VK_ESCAPE.0)) >= 0
        {
            let mut rect = RECT::default();
            GetClientRect(hwnd, &mut rect)?;
            let mut top = POINT::default();
            if !ClientToScreen(hwnd, &mut top).as_bool() || rect.right < 2 || rect.bottom < 2 {
                return Ok(());
            }
            rect.left = top.x;
            rect.top = top.y;
            rect.right += top.x;
            rect.bottom += top.y;
            let next = ((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2);
            ClipCursor(Some(&rect))?;
            clip.get_or_insert_with(|| Clip);
            let mut at = POINT::default();
            GetCursorPos(&mut at)?;
            let (dx, dy) = if center == Some(next) {
                (at.x - next.0, at.y - next.1)
            } else {
                (0, 0)
            };
            if center != Some(next) || (dx, dy) != (0, 0) {
                SetCursorPos(next.0, next.1)?;
                center = Some(next);
            }
            input.lock().unwrap().add(
                dx,
                dy,
                GetAsyncKeyState(i32::from(VK_LBUTTON.0)) < 0,
                GetAsyncKeyState(i32::from(VK_RBUTTON.0)) < 0,
            );
            thread::sleep(Duration::from_millis(4));
        }
    }
    Ok(())
}
