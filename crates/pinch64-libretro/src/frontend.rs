// SPDX-License-Identifier: GPL-3.0-or-later

//! The libretro C ABI. Every `unsafe` block here relies on the frontend keeping
//! the libretro API contract (libretro.h, `RETRO_API_VERSION` 1):
//!
//! - entry points are called from one thread, in the documented order;
//! - callback pointers stay valid until replaced or until `retro_deinit`;
//! - `retro_get_system_info`/`retro_get_system_av_info` receive writable structs;
//! - `retro_load_game` content data is readable for `size` bytes during the call;
//! - `retro_serialize`/`retro_unserialize` buffers are valid for `size` bytes.
//!
//! Frontends re-enter the core from inside callbacks: RetroArch 1.18 calls
//! `retro_set_environment` and `retro_get_system_av_info` from inside
//! `RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO` while it reinitialises its drivers.
//! So no lock is held while a frontend callback runs. The callbacks live in
//! [`CALLBACKS`], copied out under a brief lock; the session and its buffers
//! live in [`FRONTEND`], released before any callback; and the announced audio
//! rate is an atomic, [`ANNOUNCED_RATE`].

use core::ffi::{c_char, c_uint, c_void};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use pinch64_core::{AudioBatch, VideoError};

use crate::retro::{self, RetroPad};
use crate::sys;
use pinch64_host::{self as host, FieldOutcome, Session};

#[derive(Clone, Copy)]
struct Callbacks {
    environment: sys::retro_environment_t,
    video: sys::retro_video_refresh_t,
    audio_batch: sys::retro_audio_sample_batch_t,
    input_poll: sys::retro_input_poll_t,
    input_state: sys::retro_input_state_t,
    /// From `RETRO_ENVIRONMENT_GET_LOG_INTERFACE`, when the frontend offers one.
    log: sys::retro_log_printf_t,
}

const NO_CALLBACKS: Callbacks = Callbacks {
    environment: None,
    video: None,
    audio_batch: None,
    input_poll: None,
    input_state: None,
    log: None,
};

static CALLBACKS: Mutex<Callbacks> = Mutex::new(NO_CALLBACKS);

struct Frontend {
    session: Option<Session>,
    /// The presented frame. `retro_run` moves it out while the frontend reads it.
    pixels: Vec<u32>,
    last_size: Option<(u16, u16)>,
    /// An incomplete guest audio capture was already reported for this content.
    reported_audio_gap: bool,
}

static FRONTEND: Mutex<Frontend> = Mutex::new(Frontend {
    session: None,
    pixels: Vec::new(),
    last_size: None,
    reported_audio_gap: false,
});

/// Guest audio rate announced to the frontend, packed as
/// `clock_hz << 16 | clocks_per_sample`; 0 until audio is first announced.
static ANNOUNCED_RATE: AtomicU64 = AtomicU64::new(0);

fn announced_rate() -> Option<(u32, u16)> {
    let packed = ANNOUNCED_RATE.load(Ordering::Relaxed);
    (packed != 0).then_some(((packed >> 16) as u32, packed as u16))
}

fn announce_rate(rate: Option<(u32, u16)>) {
    let packed = rate.map_or(0, |(clock, per_sample)| {
        (u64::from(clock) << 16) | u64::from(per_sample)
    });
    ANNOUNCED_RATE.store(packed, Ordering::Relaxed);
}

fn frontend() -> std::sync::MutexGuard<'static, Frontend> {
    FRONTEND
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn callbacks() -> std::sync::MutexGuard<'static, Callbacks> {
    CALLBACKS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Nominal M1 field geometry and the audio rate reported before the guest has
/// programmed the AI. The frontend is told the guest rate once audio arrives.
const BASE_WIDTH: c_uint = 320;
const BASE_HEIGHT: c_uint = 240;
const MAX_WIDTH: c_uint = 640;
const MAX_HEIGHT: c_uint = 480;
const PROVISIONAL_SAMPLE_RATE: f64 = 32_000.0;
const LIBRARY_NAME: &[u8] = b"Pinch64 (M1 direct-load diagnostic)\0";
const LIBRARY_VERSION: &[u8] = concat!(env!("CARGO_PKG_VERSION"), "\0").as_bytes();
const EXTENSIONS: &[u8] = b"bin\0";

// The exported signatures must match the declarations generated from the pinned
// header. Building this array fails to compile if any of them differ.
const _: () = {
    let _ = [sys::retro_init as unsafe extern "C" fn(), retro_init];
    let _ = [sys::retro_deinit as unsafe extern "C" fn(), retro_deinit];
    let _ = [sys::retro_reset as unsafe extern "C" fn(), retro_reset];
    let _ = [sys::retro_run as unsafe extern "C" fn(), retro_run];
    let _ = [
        sys::retro_cheat_reset as unsafe extern "C" fn(),
        retro_cheat_reset,
    ];
    let _ = [
        sys::retro_unload_game as unsafe extern "C" fn(),
        retro_unload_game,
    ];
    let _ = [
        sys::retro_api_version as unsafe extern "C" fn() -> c_uint,
        retro_api_version,
    ];
    let _ = [
        sys::retro_get_region as unsafe extern "C" fn() -> c_uint,
        retro_get_region,
    ];
    let _ = [
        sys::retro_serialize_size as unsafe extern "C" fn() -> usize,
        retro_serialize_size,
    ];
    let _ = [
        sys::retro_set_environment as unsafe extern "C" fn(sys::retro_environment_t),
        retro_set_environment,
    ];
    let _ = [
        sys::retro_set_video_refresh as unsafe extern "C" fn(sys::retro_video_refresh_t),
        retro_set_video_refresh,
    ];
    let _ = [
        sys::retro_set_audio_sample as unsafe extern "C" fn(sys::retro_audio_sample_t),
        retro_set_audio_sample,
    ];
    let _ = [
        sys::retro_set_audio_sample_batch as unsafe extern "C" fn(sys::retro_audio_sample_batch_t),
        retro_set_audio_sample_batch,
    ];
    let _ = [
        sys::retro_set_input_poll as unsafe extern "C" fn(sys::retro_input_poll_t),
        retro_set_input_poll,
    ];
    let _ = [
        sys::retro_set_input_state as unsafe extern "C" fn(sys::retro_input_state_t),
        retro_set_input_state,
    ];
    let _ = [
        sys::retro_get_system_info as unsafe extern "C" fn(*mut sys::retro_system_info),
        retro_get_system_info,
    ];
    let _ = [
        sys::retro_get_system_av_info as unsafe extern "C" fn(*mut sys::retro_system_av_info),
        retro_get_system_av_info,
    ];
    let _ = [
        sys::retro_set_controller_port_device as unsafe extern "C" fn(c_uint, c_uint),
        retro_set_controller_port_device,
    ];
    let _ = [
        sys::retro_serialize as unsafe extern "C" fn(*mut c_void, usize) -> bool,
        retro_serialize,
    ];
    let _ = [
        sys::retro_unserialize as unsafe extern "C" fn(*const c_void, usize) -> bool,
        retro_unserialize,
    ];
    let _ = [
        sys::retro_cheat_set as unsafe extern "C" fn(c_uint, bool, *const c_char),
        retro_cheat_set,
    ];
    let _ = [
        sys::retro_load_game as unsafe extern "C" fn(*const sys::retro_game_info) -> bool,
        retro_load_game,
    ];
    let _ = [
        sys::retro_load_game_special
            as unsafe extern "C" fn(c_uint, *const sys::retro_game_info, usize) -> bool,
        retro_load_game_special,
    ];
    let _ = [
        sys::retro_get_memory_data as unsafe extern "C" fn(c_uint) -> *mut c_void,
        retro_get_memory_data,
    ];
    let _ = [
        sys::retro_get_memory_size as unsafe extern "C" fn(c_uint) -> usize,
        retro_get_memory_size,
    ];
};

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_set_environment(callback: sys::retro_environment_t) {
    callbacks().environment = callback;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_set_video_refresh(callback: sys::retro_video_refresh_t) {
    callbacks().video = callback;
}

/// Unused: audio is always delivered in batches.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_set_audio_sample(_callback: sys::retro_audio_sample_t) {}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_set_audio_sample_batch(callback: sys::retro_audio_sample_batch_t) {
    callbacks().audio_batch = callback;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_set_input_poll(callback: sys::retro_input_poll_t) {
    callbacks().input_poll = callback;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_set_input_state(callback: sys::retro_input_state_t) {
    callbacks().input_state = callback;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_init() {}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_deinit() {
    *callbacks() = NO_CALLBACKS;
    let mut state = frontend();
    state.session = None;
    state.last_size = None;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_api_version() -> c_uint {
    sys::RETRO_API_VERSION
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_get_system_info(info: *mut sys::retro_system_info) {
    // SAFETY: the frontend passes a writable `retro_system_info` (module contract).
    let Some(info) = (unsafe { info.as_mut() }) else {
        return;
    };
    *info = sys::retro_system_info {
        library_name: LIBRARY_NAME.as_ptr().cast(),
        library_version: LIBRARY_VERSION.as_ptr().cast(),
        valid_extensions: EXTENSIONS.as_ptr().cast(),
        need_fullpath: false,
        block_extract: false,
    };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_get_system_av_info(info: *mut sys::retro_system_av_info) {
    // SAFETY: the frontend passes a writable `retro_system_av_info` (module contract).
    let Some(info) = (unsafe { info.as_mut() }) else {
        return;
    };
    *info = av_info(announced_rate());
}

fn av_info(audio_rate: Option<(u32, u16)>) -> sys::retro_system_av_info {
    sys::retro_system_av_info {
        geometry: sys::retro_game_geometry {
            base_width: BASE_WIDTH,
            base_height: BASE_HEIGHT,
            max_width: MAX_WIDTH,
            max_height: MAX_HEIGHT,
            aspect_ratio: 4.0 / 3.0,
        },
        timing: sys::retro_system_timing {
            fps: host::field_rate(),
            sample_rate: audio_rate.map_or(PROVISIONAL_SAMPLE_RATE, |(clock, per_sample)| {
                f64::from(clock) / f64::from(per_sample)
            }),
        },
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_set_controller_port_device(_port: c_uint, _device: c_uint) {}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_reset() {
    let mut state = frontend();
    if let Some(session) = state.session.as_mut() {
        session.reset();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_run() {
    let callbacks = *callbacks();
    let pad = read_pad(callbacks.input_poll, callbacks.input_state);
    let (audio, audio_gap, pixels, (width, height)) = {
        let mut guard = frontend();
        let state = &mut *guard;
        let Some(session) = state.session.as_mut() else {
            return;
        };
        // A halted guest (a fault or a budget stop outside a field boundary)
        // keeps presenting its last frame; reset or a state load resumes it.
        let _outcome: FieldOutcome = session.run_field(retro::controller(pad));
        let audio = session.take_audio();
        let audio_gap = audio.as_ref().is_some_and(|batch| batch.incomplete)
            && !std::mem::replace(&mut state.reported_audio_gap, true);
        match session.video() {
            Ok(Some(frame)) => {
                host::to_xrgb8888(frame, &mut state.pixels);
                state.last_size = Some((frame.width, frame.height));
            }
            // No new scanout: present the previous frame again. Before the
            // first scanout that is a black frame of the nominal size, because
            // libretro expects a frame from every `retro_run`.
            Ok(None) | Err(VideoError::UnsupportedMode | VideoError::OutsideRam) => {
                if state.last_size.is_none() {
                    state.pixels.clear();
                    state.pixels.resize((BASE_WIDTH * BASE_HEIGHT) as usize, 0);
                    state.last_size = Some((BASE_WIDTH as u16, BASE_HEIGHT as u16));
                }
            }
        }
        let size = state.last_size.expect("set above");
        (audio, audio_gap, std::mem::take(&mut state.pixels), size)
    };

    if audio_gap {
        warn(
            callbacks.log,
            c"Pinch64: guest audio capture was incomplete; delivering the captured samples\n",
        );
    }
    if let Some(batch) = audio {
        submit_audio(callbacks.environment, callbacks.audio_batch, &batch);
    }
    if let Some(video) = callbacks.video {
        // SAFETY: `pixels` holds width × height XRGB8888 pixels with row pitch
        // width × 4, and stays alive for the call; the frontend copies it.
        unsafe {
            video(
                pixels.as_ptr().cast(),
                c_uint::from(width),
                c_uint::from(height),
                usize::from(width) * 4,
            )
        };
    }
    frontend().pixels = pixels;
}

/// One line through the frontend's log interface, if it offered one.
fn warn(log: sys::retro_log_printf_t, message: &core::ffi::CStr) {
    if let Some(log) = log {
        // SAFETY: frontend log callback (module contract), given a "%s" format
        // and one NUL-terminated string argument.
        unsafe {
            log(
                sys::retro_log_level::RETRO_LOG_WARN,
                c"%s".as_ptr(),
                message.as_ptr(),
            )
        };
    }
}

fn read_pad(poll: sys::retro_input_poll_t, input: sys::retro_input_state_t) -> RetroPad {
    let (Some(poll), Some(input)) = (poll, input) else {
        return RetroPad::default();
    };
    // SAFETY: frontend callbacks (module contract); libretro requires a poll per run.
    unsafe { poll() };
    let read = |device, index, id| {
        // SAFETY: as above.
        unsafe { input(0, device, index, id) }
    };
    let buttons = retro::BUTTON_MAP
        .iter()
        .filter(|(id, _, _)| read(sys::RETRO_DEVICE_JOYPAD, 0, *id) != 0)
        .fold(0_u16, |bits, (id, _, _)| bits | (1 << id));
    let analog = |index, id| read(sys::RETRO_DEVICE_ANALOG, index, id);
    RetroPad {
        buttons,
        left_x: analog(
            sys::RETRO_DEVICE_INDEX_ANALOG_LEFT,
            sys::RETRO_DEVICE_ID_ANALOG_X,
        ),
        left_y: analog(
            sys::RETRO_DEVICE_INDEX_ANALOG_LEFT,
            sys::RETRO_DEVICE_ID_ANALOG_Y,
        ),
        right_x: analog(
            sys::RETRO_DEVICE_INDEX_ANALOG_RIGHT,
            sys::RETRO_DEVICE_ID_ANALOG_X,
        ),
        right_y: analog(
            sys::RETRO_DEVICE_INDEX_ANALOG_RIGHT,
            sys::RETRO_DEVICE_ID_ANALOG_Y,
        ),
    }
}

fn submit_audio(
    environment: sys::retro_environment_t,
    audio_batch: sys::retro_audio_sample_batch_t,
    batch: &AudioBatch,
) {
    if batch.samples.is_empty() {
        return;
    }
    let rate = (batch.clock_hz, batch.clocks_per_sample);
    let previous = announced_rate();
    if previous != Some(rate)
        && batch.clocks_per_sample != 0
        && let Some(environment) = environment
    {
        // Announce first, so a re-entrant `retro_get_system_av_info` during the
        // frontend's driver reinitialisation already reports the new rate.
        announce_rate(Some(rate));
        let mut info = av_info(Some(rate));
        // SAFETY: frontend callback with a valid `retro_system_av_info`.
        let accepted = unsafe {
            environment(
                sys::RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO,
                (&raw mut info).cast(),
            )
        };
        if !accepted {
            announce_rate(previous);
        }
    }
    let Some(audio_batch) = audio_batch else {
        return;
    };
    let mut frames = batch.samples.as_flattened();
    while !frames.is_empty() {
        // SAFETY: frontend callback; `frames` holds interleaved stereo i16 pairs.
        let taken = unsafe { audio_batch(frames.as_ptr(), frames.len() / 2) };
        if taken == 0 {
            break;
        }
        frames = &frames[(taken * 2).min(frames.len())..];
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_serialize_size() -> usize {
    frontend().session.as_ref().map_or(0, retro::state_size)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_serialize(data: *mut c_void, size: usize) -> bool {
    if data.is_null() {
        return false;
    }
    // SAFETY: the frontend passes a writable buffer of `size` bytes (module contract).
    let out = unsafe { core::slice::from_raw_parts_mut(data.cast::<u8>(), size) };
    frontend()
        .session
        .as_ref()
        .is_some_and(|session| retro::save_state(session, out))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_unserialize(data: *const c_void, size: usize) -> bool {
    if data.is_null() {
        return false;
    }
    // SAFETY: the frontend passes a readable buffer of `size` bytes (module contract).
    let input = unsafe { core::slice::from_raw_parts(data.cast::<u8>(), size) };
    frontend()
        .session
        .as_mut()
        .is_some_and(|session| retro::restore_state(session, input))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_cheat_reset() {}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_cheat_set(_index: c_uint, _enabled: bool, _code: *const c_char) {}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_load_game(game: *const sys::retro_game_info) -> bool {
    // SAFETY: a non-null `game` is readable, and its `data` is readable for
    // `size` bytes during this call (module contract).
    let Some(game) = (unsafe { game.as_ref() }) else {
        return false;
    };
    if game.data.is_null() {
        return false;
    }
    // SAFETY: as above.
    let program = unsafe { core::slice::from_raw_parts(game.data.cast::<u8>(), game.size) };
    let Some(environment) = callbacks().environment else {
        return false;
    };
    let mut format = sys::retro_pixel_format::RETRO_PIXEL_FORMAT_XRGB8888;
    // SAFETY: frontend callback with a valid `retro_pixel_format`.
    if !unsafe {
        environment(
            sys::RETRO_ENVIRONMENT_SET_PIXEL_FORMAT,
            (&raw mut format).cast(),
        )
    } {
        return false;
    }
    describe_inputs(environment);
    let mut log = sys::retro_log_callback { log: None };
    // SAFETY: frontend callback with a writable `retro_log_callback`.
    if unsafe {
        environment(
            sys::RETRO_ENVIRONMENT_GET_LOG_INTERFACE,
            (&raw mut log).cast(),
        )
    } {
        callbacks().log = log.log;
    }
    match Session::load(program) {
        Ok(session) => {
            let mut state = frontend();
            state.session = Some(session);
            state.reported_audio_gap = false;
            state.last_size = None;
            announce_rate(None);
            true
        }
        Err(_) => false,
    }
}

fn describe_inputs(environment: unsafe extern "C" fn(c_uint, *mut c_void) -> bool) {
    const NAMES: [&[u8]; 14] = [
        b"A\0",
        b"B\0",
        b"Z\0",
        b"Start\0",
        b"D-Pad Up\0",
        b"D-Pad Down\0",
        b"D-Pad Left\0",
        b"D-Pad Right\0",
        b"L\0",
        b"R\0",
        b"Stick X\0",
        b"Stick Y\0",
        b"C Buttons X\0",
        b"C Buttons Y\0",
    ];
    let joypad = retro::BUTTON_MAP
        .iter()
        .zip(NAMES)
        .map(|((id, _, _), name)| (sys::RETRO_DEVICE_JOYPAD, 0, *id, name));
    let analog = [
        (
            sys::RETRO_DEVICE_INDEX_ANALOG_LEFT,
            sys::RETRO_DEVICE_ID_ANALOG_X,
            NAMES[10],
        ),
        (
            sys::RETRO_DEVICE_INDEX_ANALOG_LEFT,
            sys::RETRO_DEVICE_ID_ANALOG_Y,
            NAMES[11],
        ),
        (
            sys::RETRO_DEVICE_INDEX_ANALOG_RIGHT,
            sys::RETRO_DEVICE_ID_ANALOG_X,
            NAMES[12],
        ),
        (
            sys::RETRO_DEVICE_INDEX_ANALOG_RIGHT,
            sys::RETRO_DEVICE_ID_ANALOG_Y,
            NAMES[13],
        ),
    ]
    .map(|(index, id, name)| (sys::RETRO_DEVICE_ANALOG, index, id, name));
    let mut descriptors: Vec<sys::retro_input_descriptor> = joypad
        .chain(analog)
        .map(|(device, index, id, name)| sys::retro_input_descriptor {
            port: 0,
            device,
            index,
            id,
            description: name.as_ptr().cast(),
        })
        .collect();
    descriptors.push(sys::retro_input_descriptor {
        port: 0,
        device: 0,
        index: 0,
        id: 0,
        description: core::ptr::null(),
    });
    // SAFETY: frontend callback with a null-terminated descriptor array whose
    // strings are static. The frontend copies the array during the call.
    unsafe {
        environment(
            sys::RETRO_ENVIRONMENT_SET_INPUT_DESCRIPTORS,
            descriptors.as_mut_ptr().cast(),
        )
    };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_load_game_special(
    _kind: c_uint,
    _info: *const sys::retro_game_info,
    _count: usize,
) -> bool {
    false
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_unload_game() {
    let mut state = frontend();
    state.session = None;
    announce_rate(None);
    state.last_size = None;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_get_region() -> c_uint {
    sys::RETRO_REGION_NTSC
}

/// No save RAM or other memory regions are exposed in M1.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_get_memory_data(_id: c_uint) -> *mut c_void {
    core::ptr::null_mut()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_get_memory_size(_id: c_uint) -> usize {
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc;
    use std::time::Duration;

    /// The M1 diagnostic: it programs the AI, so a run announces the guest
    /// audio rate through `RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO`.
    const FIXTURE: &[u8] = include_bytes!("../../../cases/m1-input-video-audio/program.bin");

    static ANNOUNCED_SAMPLE_RATE: AtomicU64 = AtomicU64::new(0);
    static SERIALIZE_SIZE: AtomicUsize = AtomicUsize::new(0);
    static VIDEO_FRAMES: AtomicUsize = AtomicUsize::new(0);
    static AUDIO_FRAMES: AtomicUsize = AtomicUsize::new(0);

    /// Re-enters the core from inside `SET_SYSTEM_AV_INFO`, as RetroArch 1.18
    /// does while reinitialising its drivers.
    unsafe extern "C" fn environment(command: c_uint, _data: *mut c_void) -> bool {
        match command {
            sys::RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO => {
                // SAFETY: test frontend; a writable struct is passed.
                unsafe {
                    retro_set_environment(Some(environment));
                    let mut info = av_info(None);
                    retro_get_system_av_info(&raw mut info);
                    ANNOUNCED_SAMPLE_RATE
                        .store(info.timing.sample_rate.to_bits(), Ordering::SeqCst);
                }
                true
            }
            sys::RETRO_ENVIRONMENT_SET_PIXEL_FORMAT
            | sys::RETRO_ENVIRONMENT_SET_INPUT_DESCRIPTORS => true,
            _ => false,
        }
    }

    /// Re-enters an entry point that needs the session.
    unsafe extern "C" fn video(
        _data: *const c_void,
        _width: c_uint,
        _height: c_uint,
        _pitch: usize,
    ) {
        // SAFETY: test frontend.
        SERIALIZE_SIZE.store(unsafe { retro_serialize_size() }, Ordering::SeqCst);
        VIDEO_FRAMES.fetch_add(1, Ordering::SeqCst);
    }

    unsafe extern "C" fn audio(_data: *const i16, frames: usize) -> usize {
        AUDIO_FRAMES.fetch_add(frames, Ordering::SeqCst);
        frames
    }

    unsafe extern "C" fn poll() {}

    unsafe extern "C" fn input(_port: c_uint, _device: c_uint, _index: c_uint, _id: c_uint) -> i16 {
        0
    }

    #[test]
    fn frontend_callbacks_may_reenter_the_core() {
        let (done, finished) = mpsc::channel();
        std::thread::spawn(move || {
            // SAFETY: a single-threaded test frontend calling the entry points
            // in the documented order with valid arguments.
            unsafe {
                retro_set_environment(Some(environment));
                retro_set_video_refresh(Some(video));
                retro_set_audio_sample_batch(Some(audio));
                retro_set_input_poll(Some(poll));
                retro_set_input_state(Some(input));
                retro_init();
                let game = sys::retro_game_info {
                    path: core::ptr::null(),
                    data: FIXTURE.as_ptr().cast(),
                    size: FIXTURE.len(),
                    meta: core::ptr::null(),
                };
                assert!(retro_load_game(&raw const game));
                for _ in 0..4 {
                    retro_run();
                }
                retro_unload_game();
                retro_deinit();
            }
            done.send(()).unwrap();
        });
        finished
            .recv_timeout(Duration::from_secs(60))
            .expect("four runs complete: no lock is held across a frontend callback");
        assert_eq!(VIDEO_FRAMES.load(Ordering::SeqCst), 4);
        assert!(AUDIO_FRAMES.load(Ordering::SeqCst) > 0);
        assert!(SERIALIZE_SIZE.load(Ordering::SeqCst) > 0);
        // cases/m1-input-video-audio: clock_hz 48,681,818 and 1,521 clocks per sample.
        assert_eq!(
            f64::from_bits(ANNOUNCED_SAMPLE_RATE.load(Ordering::SeqCst)),
            48_681_818.0 / 1_521.0
        );
    }
}
