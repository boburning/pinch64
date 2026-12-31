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

use ::windows::Win32::UI::Input::{
    GetRawInputData, HRAWINPUT, MOUSE_MOVE_ABSOLUTE, RAWINPUT, RAWINPUTHEADER, RID_INPUT,
    RIM_TYPEMOUSE,
};
use std::{
    cell::RefCell,
    sync::{Arc, Weak},
};

thread_local! {
    static ACTIVE: RefCell<Weak<Mutex<Input>>> = const { RefCell::new(Weak::new()) };
}

pub(super) fn listen(input: &Arc<Mutex<Input>>) {
    ACTIVE.with(|active| *active.borrow_mut() = Arc::downgrade(input));
}

// Winit already registers foreground raw input and device changes for its
// message window. Observe those messages without taking over registration
// or consuming the messages needed by the rest of the application.
pub(crate) fn install() -> std::result::Result<(), slint::PlatformError> {
    use slint::winit_030::{
        SlintEvent,
        winit::{event_loop::EventLoop, platform::windows::EventLoopBuilderExtWindows},
    };
    let mut builder = EventLoop::<SlintEvent>::with_user_event();
    builder.with_msg_hook(|msg| {
        // SAFETY: winit lends its MSG for the duration of this hook.
        let msg = unsafe { &*msg.cast::<MSG>() };
        if matches!(msg.message, WM_INPUT | WM_INPUT_DEVICE_CHANGE)
            && let Some(shared) = ACTIVE.with(|active| active.borrow().upgrade())
        {
            raw_input(msg, &shared);
        }
        false
    });
    slint::BackendSelector::new()
        .with_winit_event_loop_builder(builder)
        .select()
}

fn raw_input(msg: &MSG, shared: &Mutex<Input>) {
    if msg.message == WM_INPUT_DEVICE_CHANGE {
        if msg.wParam.0 == GIDC_REMOVAL as usize {
            let mut state = shared.lock().unwrap();
            state.removed = true;
            state.heartbeat = None;
        }
        return;
    }
    let mut raw = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    // SAFETY: WM_INPUT supplies a handle valid until dispatch. The buffer
    // is aligned for RAWINPUT and the size is its capacity in bytes.
    let read = unsafe {
        GetRawInputData(
            HRAWINPUT(msg.lParam.0 as *mut _),
            RID_INPUT,
            Some(std::ptr::from_mut(&mut raw).cast()),
            &mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        )
    };
    if read != size_of::<RAWINPUT>() as u32 || raw.header.dwType != RIM_TYPEMOUSE.0 {
        return;
    }
    // SAFETY: the size and mouse discriminant were checked above.
    let mouse = unsafe { raw.data.mouse };
    let mut input = shared.lock().unwrap();
    if mouse.usFlags.0 & MOUSE_MOVE_ABSOLUTE.0 != 0 {
        input.removed = true;
        input.heartbeat = None;
    } else if input.ready {
        input.dx = input.dx.saturating_add(mouse.lLastX);
        input.dy = input.dy.saturating_add(mouse.lLastY);
    }
}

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
            ClipCursor(Some(&rect))?;
            clip.get_or_insert_with(|| Clip);
            input.lock().unwrap().add(
                0,
                0,
                GetAsyncKeyState(i32::from(VK_LBUTTON.0)) < 0,
                GetAsyncKeyState(i32::from(VK_RBUTTON.0)) < 0,
            );
            thread::sleep(Duration::from_millis(4));
        }
    }
    Ok(())
}
