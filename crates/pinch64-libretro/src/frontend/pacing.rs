// SPDX-License-Identifier: GPL-3.0-or-later

//! One passive sample at the first run. The frontend owns all pacing decisions.

use super::{callbacks, sys};
use core::ffi::{c_uint, c_void};
use std::ffi::CString;

type Environment = unsafe extern "C" fn(c_uint, *mut c_void) -> bool;

#[derive(Clone, Copy)]
pub(super) enum Audio {
    Unsupported,
    Waiting,
    Inactive,
    Active { occupancy: u32, underrun: bool },
}

unsafe extern "C" fn receive(active: bool, occupancy: c_uint, underrun: bool) {
    let mut cb = callbacks();
    if let Some(sample) = &mut cb.pacing {
        *sample = if active {
            Audio::Active {
                occupancy,
                underrun,
            }
        } else {
            Audio::Inactive
        };
    }
}

pub(super) fn start(environment: Environment) {
    callbacks().pacing = Some(Audio::Waiting);
    let mut registration = sys::retro_audio_buffer_status_callback {
        callback: Some(receive),
    };
    // SAFETY: the frontend copies this registration during the call. The
    // function remains valid through deinit and holds no content pointer.
    if !unsafe {
        environment(
            sys::RETRO_ENVIRONMENT_SET_AUDIO_BUFFER_STATUS_CALLBACK,
            (&raw mut registration).cast(),
        )
    } {
        callbacks().pacing = Some(Audio::Unsupported);
    }
}

/// Also cancel on unload or deinit before the first field.
pub(super) fn stop() -> Option<Audio> {
    let (audio, environment) = {
        let mut cb = callbacks();
        (cb.pacing.take()?, cb.environment?)
    };
    if !matches!(audio, Audio::Unsupported) {
        // SAFETY: null unregisters the callback per libretro.h.
        unsafe {
            environment(
                sys::RETRO_ENVIRONMENT_SET_AUDIO_BUFFER_STATUS_CALLBACK,
                core::ptr::null_mut(),
            );
        }
    }
    Some(audio)
}

fn report(environment: Environment, audio: Audio) -> String {
    let mut state = sys::retro_throttle_state { mode: 0, rate: 0.0 };
    // SAFETY: writable output for the duration of the query.
    let throttle = if unsafe {
        environment(
            sys::RETRO_ENVIRONMENT_GET_THROTTLE_STATE,
            (&raw mut state).cast(),
        )
    } {
        if state.rate.is_finite() && state.rate > 0.0 {
            format!("mode {}, target {} Hz", state.mode, state.rate)
        } else {
            format!("mode {}, no fixed target", state.mode)
        }
    } else {
        "unavailable".into()
    };
    let buffer = match audio {
        Audio::Unsupported => "unsupported".into(),
        Audio::Waiting => "registered, no sample".into(),
        Audio::Inactive => "inactive".into(),
        Audio::Active {
            occupancy,
            underrun,
        } => {
            format!("{occupancy}% full, underrun likely {underrun}")
        }
    };
    format!("Pinch64 first run, frontend throttle {throttle}, audio buffer {buffer}\n")
}

pub(super) fn observe() {
    let Some(audio) = stop() else { return };
    let super::Callbacks {
        log, environment, ..
    } = *callbacks();
    if let (Some(log), Some(environment)) = (log, environment) {
        let message =
            CString::new(report(environment, audio)).expect("numeric fields and literals");
        // SAFETY: frontend logger with one NUL-terminated string argument.
        unsafe {
            log(
                sys::retro_log_level::RETRO_LOG_INFO,
                c"%s".as_ptr(),
                message.as_ptr(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static CANCELLED: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn supported(command: u32, data: *mut c_void) -> bool {
        // Re-entry must be possible throughout registration and teardown.
        drop(callbacks());
        // SAFETY: the probe passes the pinned ABI structures for these commands.
        unsafe {
            match command {
                62 if data.is_null() => {
                    CANCELLED.fetch_add(1, Ordering::Relaxed);
                }
                62 => {
                    let registration = &*data.cast::<sys::retro_audio_buffer_status_callback>();
                    if let Some(deliver) = registration.callback {
                        deliver(true, 47, true);
                    }
                }
                65607 => {
                    *data.cast::<sys::retro_throttle_state>() = sys::retro_throttle_state {
                        mode: 2,
                        rate: 120.0,
                    };
                }
                _ => return false,
            }
        }
        true
    }

    unsafe extern "C" fn unsupported(_: u32, _: *mut c_void) -> bool {
        false
    }

    #[test]
    fn registration_is_scoped_and_availability_requires_a_sample() {
        let _instance = super::super::tests::INSTANCE.lock().unwrap();
        CANCELLED.store(0, Ordering::Relaxed);
        callbacks().environment = Some(supported);
        start(supported);
        let first = report(supported, stop().unwrap());
        assert!(first.contains("mode 2, target 120 Hz"));
        assert!(first.contains("47% full, underrun likely true"));
        assert!(stop().is_none());
        assert_eq!(CANCELLED.load(Ordering::Relaxed), 1);
        start(supported);
        // SAFETY: simulate a newer inactive sample with meaningless metrics.
        unsafe { receive(false, 96, true) };
        assert!(report(supported, stop().unwrap()).ends_with("buffer inactive\n"));
        assert!(report(unsupported, Audio::Waiting).contains("registered, no sample"));
        start(unsupported);
        let absent = report(unsupported, stop().unwrap());
        assert!(absent.contains("throttle unavailable, audio buffer unsupported"));
        assert_eq!(CANCELLED.load(Ordering::Relaxed), 2);
        start(supported);
        // SAFETY: unload and deinit without running a field.
        unsafe {
            super::super::retro_unload_game();
            super::super::retro_deinit();
        }
        assert_eq!(CANCELLED.load(Ordering::Relaxed), 3);
    }
}
