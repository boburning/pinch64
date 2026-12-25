// SPDX-License-Identifier: GPL-3.0-or-later

use std::marker::PhantomData;

use windows::Win32::System::Power::{
    ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
};

/// Windows keeps this for the thread that asked, so it can't move to another.
pub struct Request(PhantomData<*const ()>);

impl Request {
    pub fn new() -> Self {
        // SAFETY: The call takes only flags and changes only this thread's
        // own request. If Windows refuses, the usual settings stay.
        unsafe {
            SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED)
        };
        Self(PhantomData)
    }
}

/// Without `ES_CONTINUOUS`, this restarts the idle timers once.
pub fn wake() {
    // SAFETY: As in `Request::new`.
    unsafe { SetThreadExecutionState(ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED) };
}

impl Drop for Request {
    fn drop(&mut self) {
        // SAFETY: As above. Without other flags, this ends the request.
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    }
}
