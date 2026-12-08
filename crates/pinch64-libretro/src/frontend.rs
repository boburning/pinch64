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
//! rate and maximum frame size are atomics, [`ANNOUNCED_RATE`] and
//! [`ANNOUNCED_MAX`].

use core::ffi::{c_char, c_uint, c_void};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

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
    /// The latest scanout, converted; it becomes `shown` once presented.
    pending: Vec<u32>,
    /// The frame last passed to the frontend. Frontends keep that pointer:
    /// RetroArch redraws its cached frame (`video_driver_cached_frame`) from
    /// it, with the geometry of the latest call, dupes included. So the buffer
    /// changes only when the next frame is presented, and lives until unload.
    /// `retro_run` moves it out (not its heap buffer) while the frontend reads it.
    shown: Vec<u32>,
    /// Size of `shown`, which a dupe repeats.
    presented: Option<(u16, u16)>,
    /// The frontend accepts a null frame as "present the previous one again"
    /// (`RETRO_ENVIRONMENT_GET_CAN_DUPE`).
    can_dupe: bool,
    /// An incomplete guest audio capture was already reported for this content.
    reported_audio_gap: bool,
    /// A guest halt was reported; cleared when reset or a state load resumes.
    reported_halt: bool,
}

static FRONTEND: Mutex<Frontend> = Mutex::new(Frontend {
    session: None,
    pending: Vec::new(),
    shown: Vec::new(),
    presented: None,
    can_dupe: false,
    reported_audio_gap: false,
    reported_halt: false,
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

/// Maximum frame size announced to the frontend, packed as `width << 16 |
/// height`; 0 means the initial [`MAX_WIDTH`] × [`MAX_HEIGHT`].
static ANNOUNCED_MAX: AtomicU32 = AtomicU32::new(0);

fn announced_max() -> (u16, u16) {
    match ANNOUNCED_MAX.load(Ordering::Relaxed) {
        0 => (MAX_WIDTH as u16, MAX_HEIGHT as u16),
        packed => ((packed >> 16) as u16, packed as u16),
    }
}

fn announce_max(max: Option<(u16, u16)>) {
    let packed = max.map_or(0, |(width, height)| {
        (u32::from(width) << 16) | u32::from(height)
    });
    ANNOUNCED_MAX.store(packed, Ordering::Relaxed);
}

/// A frame larger than the announced maximum was refused by the frontend and
/// reported; reset with the content.
static REPORTED_SIZE_REFUSAL: AtomicBool = AtomicBool::new(false);

/// The maximum to announce before presenting a `size` frame, if `max` is too
/// small in either dimension. It only grows, so frames that fitted still fit.
fn larger_max(max: (u16, u16), size: (u16, u16)) -> Option<(u16, u16)> {
    (size.0 > max.0 || size.1 > max.1).then(|| (max.0.max(size.0), max.1.max(size.1)))
}

/// Tell the frontend the current rate and maximum frame size with
/// `RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO`. They are recorded first, so a
/// re-entrant `retro_get_system_av_info` during the frontend's driver
/// reinitialisation already reports them, and restored if the frontend refuses.
fn announce_av(
    environment: sys::retro_environment_t,
    rate: Option<(u32, u16)>,
    max: (u16, u16),
) -> bool {
    let Some(environment) = environment else {
        return false;
    };
    let previous = (announced_rate(), ANNOUNCED_MAX.load(Ordering::Relaxed));
    announce_rate(rate);
    announce_max(Some(max));
    let mut info = av_info();
    // SAFETY: frontend callback with a valid `retro_system_av_info`.
    let accepted = unsafe {
        environment(
            sys::RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO,
            (&raw mut info).cast(),
        )
    };
    if !accepted {
        announce_rate(previous.0);
        ANNOUNCED_MAX.store(previous.1, Ordering::Relaxed);
    }
    accepted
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

/// Nominal M1 field geometry, the initial maximum frame size, and the audio
/// rate reported before the guest has programmed the AI. The frontend is told
/// the guest rate once audio arrives, and a larger maximum before presenting a
/// frame that exceeds it.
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
    state.shown = Vec::new();
    state.presented = None;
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
    *info = av_info();
}

/// The announced timing and geometry.
fn av_info() -> sys::retro_system_av_info {
    let audio_rate = announced_rate();
    let (max_width, max_height) = announced_max();
    sys::retro_system_av_info {
        geometry: sys::retro_game_geometry {
            base_width: BASE_WIDTH,
            base_height: BASE_HEIGHT,
            max_width: c_uint::from(max_width),
            max_height: c_uint::from(max_height),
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
        state.reported_halt = false;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_run() {
    let callbacks = *callbacks();
    let pad = read_pad(callbacks.input_poll, callbacks.input_state);
    let (audio, audio_gap, halted, fresh, can_dupe) = {
        let mut guard = frontend();
        let state = &mut *guard;
        let Some(session) = state.session.as_mut() else {
            return;
        };
        // A halted guest (a fault or a budget stop outside a field boundary)
        // keeps presenting its last frame; reset or a state load resumes it.
        let outcome = session.run_field(retro::controller(pad));
        let halted = matches!(outcome, FieldOutcome::Halted(_))
            && !std::mem::replace(&mut state.reported_halt, true);
        let audio = session.take_audio();
        let audio_gap = audio.as_ref().is_some_and(|batch| batch.incomplete)
            && !std::mem::replace(&mut state.reported_audio_gap, true);
        // A new scanout, converted into `pending` and checked to hold
        // width × height pixels rather than trusted from its producer.
        let fresh = match session.video() {
            Ok(Some(frame)) => {
                host::to_xrgb8888(frame, &mut state.pending);
                let whole =
                    state.pending.len() == usize::from(frame.width) * usize::from(frame.height);
                whole.then_some((frame.width, frame.height))
            }
            Ok(None) | Err(VideoError::UnsupportedMode | VideoError::OutsideRam) => None,
        };
        (audio, audio_gap, halted, fresh, state.can_dupe)
    };

    if halted {
        warn(
            callbacks.log,
            c"Pinch64: the guest stopped (a fault, or a field that did not finish); reset or a state load resumes it\n",
        );
    }
    if audio_gap {
        warn(
            callbacks.log,
            c"Pinch64: guest audio capture was incomplete; delivering the captured samples\n",
        );
    }
    if let Some(batch) = audio {
        submit_audio(callbacks.environment, callbacks.audio_batch, &batch);
    }
    // A new frame larger than the announced maximum is presented only once
    // the frontend accepts a maximum that fits it.
    let new = fresh.filter(|&size| match larger_max(announced_max(), size) {
        None => true,
        Some(max) => {
            let accepted = announce_av(callbacks.environment, announced_rate(), max);
            if !accepted && !REPORTED_SIZE_REFUSAL.swap(true, Ordering::Relaxed) {
                warn(callbacks.log, SIZE_REFUSED);
            }
            accepted
        }
    });
    // Without a new frame, a frontend that accepts dupes
    // (`RETRO_ENVIRONMENT_GET_CAN_DUPE`) gets one; any other gets the frame it
    // last received again, or black of the nominal size before the first, as
    // libretro expects a frame from every `retro_run`.
    let base = (BASE_WIDTH as u16, BASE_HEIGHT as u16);
    let (shown, (width, height)) = {
        let mut state = frontend();
        let state = &mut *state;
        if let Some(size) = new {
            std::mem::swap(&mut state.pending, &mut state.shown);
            state.presented = Some(size);
        } else if !can_dupe && state.presented.is_none() {
            state.shown.clear();
            state.shown.resize((BASE_WIDTH * BASE_HEIGHT) as usize, 0);
            state.presented = Some(base);
        }
        let present = new.is_some() || !can_dupe;
        (
            present.then(|| std::mem::take(&mut state.shown)),
            state.presented.unwrap_or(base),
        )
    };
    if let Some(video) = callbacks.video {
        let data = shown.as_ref().map_or(core::ptr::null(), |pixels| {
            debug_assert_eq!(pixels.len(), usize::from(width) * usize::from(height));
            pixels.as_ptr().cast()
        });
        // SAFETY: `data` is null (a dupe the frontend agreed to, which reads
        // no pixels) or `shown`: width × height XRGB8888 pixels (checked when
        // converted, or the black frame) with row pitch width × 4. The heap
        // buffer stays unchanged until the next presented frame, so a
        // frontend may keep the pointer, as RetroArch does. A dupe carries the
        // geometry of that buffer.
        unsafe {
            video(
                data,
                c_uint::from(width),
                c_uint::from(height),
                usize::from(width) * 4,
            )
        };
    }
    if let Some(pixels) = shown {
        frontend().shown = pixels;
    }
}

const SIZE_REFUSED: &core::ffi::CStr =
    c"Pinch64: the frontend refused a larger maximum frame size; larger frames are not presented\n";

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
    if announced_rate() != Some(rate) && batch.clocks_per_sample != 0 {
        announce_av(environment, Some(rate), announced_max());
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
    let mut state = frontend();
    let restored = state
        .session
        .as_mut()
        .is_some_and(|session| retro::restore_state(session, input));
    if restored {
        state.reported_halt = false;
    }
    restored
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
    let mut can_dupe = false;
    // SAFETY: frontend callback with a writable `bool`.
    let can_dupe = unsafe {
        environment(
            sys::RETRO_ENVIRONMENT_GET_CAN_DUPE,
            (&raw mut can_dupe).cast(),
        )
    } && can_dupe;
    match Session::load(program) {
        Ok(session) => {
            let mut state = frontend();
            state.session = Some(session);
            state.can_dupe = can_dupe;
            state.reported_audio_gap = false;
            state.reported_halt = false;
            state.shown = Vec::new();
            state.presented = None;
            announce_rate(None);
            announce_max(None);
            REPORTED_SIZE_REFUSAL.store(false, Ordering::Relaxed);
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
    announce_max(None);
    state.shown = Vec::new();
    state.presented = None;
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

    /// The core is one process-wide libretro instance: tests take turns.
    static INSTANCE: Mutex<()> = Mutex::new(());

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
                    let mut info = av_info();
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
    fn the_announced_maximum_grows_to_fit_each_frame() {
        let initial = (MAX_WIDTH as u16, MAX_HEIGHT as u16);
        assert_eq!(larger_max(initial, (320, 240)), None);
        assert_eq!(larger_max(initial, (640, 480)), None);
        // An 800-pixel-wide field, as a direct-load program may configure.
        assert_eq!(larger_max(initial, (800, 240)), Some((800, 480)));
        assert_eq!(larger_max((800, 480), (640, 511)), Some((800, 511)));
    }

    /// Sets up an 800×240 scanout and idles. Assembled from this source with
    /// `llvm-mc -triple=mips64-unknown-none -mcpu=mips3` and `llvm-objcopy -O
    /// binary --only-section=.text` (LLVM 18.1.3):
    ///
    /// ```text
    /// lui $17, 0xA440                                   # VI registers
    /// lui $8, 0x0080; ori $8, $8, 0x03A0; sw $8, 0x24($17)  # H_VIDEO 0x80..0x3A0: 800 pixels
    /// lui $8, 0x0025; ori $8, $8, 0x0205; sw $8, 0x28($17)  # V_VIDEO 0x25..0x205: 240 lines
    /// lui $8, 0x0010; sw $8, 0x04($17)                  # ORIGIN 0x00100000
    /// addiu $8, $0, 800; sw $8, 0x08($17)               # WIDTH 800
    /// addiu $8, $0, 0x400; sw $8, 0x30($17); sw $8, 0x34($17)  # 1:1 scales
    /// addiu $8, $0, 0x302; sw $8, 0x00($17)             # CTRL: RGBA5551
    /// idle: beq $0, $0, idle; nop
    /// ```
    const WIDE_FIELD: [u32; 18] = [
        0x3c11_a440,
        0x3c08_0080,
        0x3508_03a0,
        0xae28_0024,
        0x3c08_0025,
        0x3508_0205,
        0xae28_0028,
        0x3c08_0010,
        0xae28_0004,
        0x2408_0320,
        0xae28_0008,
        0x2408_0400,
        0xae28_0030,
        0xae28_0034,
        0x2408_0302,
        0xae28_0000,
        0x1000_ffff,
        0x0000_0000,
    ];

    static ACCEPT_AV_INFO: AtomicBool = AtomicBool::new(true);
    /// The largest maximum width the frontend accepted.
    static ACCEPTED_MAX_WIDTH: AtomicU32 = AtomicU32::new(0);
    /// Per video call: whether it was a dupe, its width and pitch, and the
    /// accepted maximum width at the time.
    static PRESENTED: Mutex<Vec<(bool, c_uint, usize, c_uint)>> = Mutex::new(Vec::new());
    /// The last non-null frame pointer, kept as RetroArch's video driver keeps
    /// it to redraw on a dupe or a menu refresh.
    static CACHED_FRAME: AtomicUsize = AtomicUsize::new(0);
    /// Per video call: a hash of what the cached frame pointer shows with the
    /// geometry of that call, as RetroArch would redraw it.
    static REDRAWN: Mutex<Vec<u64>> = Mutex::new(Vec::new());

    unsafe extern "C" fn negotiating_environment(command: c_uint, data: *mut c_void) -> bool {
        match command {
            sys::RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO => {
                let accept = ACCEPT_AV_INFO.load(Ordering::SeqCst);
                if accept {
                    // SAFETY: the core passes a `retro_system_av_info`.
                    let info = unsafe { &*data.cast::<sys::retro_system_av_info>() };
                    ACCEPTED_MAX_WIDTH.store(info.geometry.max_width, Ordering::SeqCst);
                }
                accept
            }
            sys::RETRO_ENVIRONMENT_GET_CAN_DUPE => {
                // SAFETY: the core passes a writable `bool`.
                unsafe { data.cast::<bool>().write(CAN_DUPE.load(Ordering::SeqCst)) };
                true
            }
            sys::RETRO_ENVIRONMENT_SET_PIXEL_FORMAT
            | sys::RETRO_ENVIRONMENT_SET_INPUT_DESCRIPTORS => true,
            _ => false,
        }
    }

    unsafe extern "C" fn checked_video(
        data: *const c_void,
        width: c_uint,
        height: c_uint,
        pitch: usize,
    ) {
        use std::hash::{DefaultHasher, Hasher};
        if !data.is_null() {
            CACHED_FRAME.store(data as usize, Ordering::SeqCst);
        }
        let cached = CACHED_FRAME.load(Ordering::SeqCst) as *const u8;
        // A dupe before any frame leaves RetroArch nothing to redraw.
        let mut hash = DefaultHasher::new();
        if !cached.is_null() {
            // SAFETY: what this checks: the core keeps the frame it last passed
            // valid, unchanged and at least `height * pitch` bytes long until
            // it passes another, so a frontend may redraw it with a dupe's
            // geometry.
            hash.write(unsafe { core::slice::from_raw_parts(cached, height as usize * pitch) });
        }
        REDRAWN.lock().unwrap().push(hash.finish());
        PRESENTED.lock().unwrap().push((
            data.is_null(),
            width,
            pitch,
            ACCEPTED_MAX_WIDTH.load(Ordering::SeqCst),
        ));
    }

    /// Run a program for `fields` fields with a frontend that accepts or
    /// refuses `SET_SYSTEM_AV_INFO`, with or without dupes; the video calls.
    fn run_negotiating(
        words: &[u32],
        fields: usize,
        accept: bool,
        can_dupe: bool,
    ) -> (Vec<(bool, c_uint, usize, c_uint)>, c_uint) {
        let program: Vec<u8> = words.iter().flat_map(|w| w.to_be_bytes()).collect();
        ACCEPT_AV_INFO.store(accept, Ordering::SeqCst);
        CAN_DUPE.store(can_dupe, Ordering::SeqCst);
        ACCEPTED_MAX_WIDTH.store(MAX_WIDTH, Ordering::SeqCst);
        PRESENTED.lock().unwrap().clear();
        REDRAWN.lock().unwrap().clear();
        CACHED_FRAME.store(0, Ordering::SeqCst);
        // SAFETY: a single-threaded test frontend calling the entry points in
        // the documented order with valid arguments.
        let announced = unsafe {
            retro_set_environment(Some(negotiating_environment));
            retro_set_video_refresh(Some(checked_video));
            retro_set_audio_sample_batch(Some(audio));
            retro_set_input_poll(Some(poll));
            retro_set_input_state(Some(input));
            retro_init();
            let game = sys::retro_game_info {
                path: core::ptr::null(),
                data: program.as_ptr().cast(),
                size: program.len(),
                meta: core::ptr::null(),
            };
            assert!(retro_load_game(&raw const game));
            for _ in 0..fields {
                retro_run();
            }
            let mut info = av_info();
            retro_get_system_av_info(&raw mut info);
            retro_unload_game();
            retro_deinit();
            info.geometry.max_width
        };
        CACHED_FRAME.store(0, Ordering::SeqCst);
        (PRESENTED.lock().unwrap().clone(), announced)
    }

    fn run_wide_field(
        accept: bool,
        can_dupe: bool,
    ) -> (Vec<(bool, c_uint, usize, c_uint)>, c_uint) {
        run_negotiating(&WIDE_FIELD, 2, accept, can_dupe)
    }

    #[test]
    fn a_frame_wider_than_announced_is_presented_only_after_the_frontend_accepts() {
        let _instance = INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
        let (presented, announced) = run_wide_field(true, false);
        assert_eq!(presented, [(false, 800, 3200, 800); 2]);
        assert_eq!(announced, 800);

        // Refused, without dupes: the frame the frontend last got is passed
        // again (here nothing yet, so black of the nominal size).
        let (presented, announced) = run_wide_field(false, false);
        assert_eq!(
            presented,
            [(false, BASE_WIDTH, BASE_WIDTH as usize * 4, MAX_WIDTH); 2]
        );
        assert_eq!(announced, MAX_WIDTH);

        // Refused, with dupes: the dupe repeats what the frontend last got (here
        // nothing yet, so the nominal size), never the refused geometry.
        let (presented, announced) = run_wide_field(false, true);
        assert_eq!(
            presented,
            [(true, BASE_WIDTH, BASE_WIDTH as usize * 4, MAX_WIDTH); 2]
        );
        assert_eq!(announced, MAX_WIDTH);
    }

    /// Scans out 320×240 from the program's own words at 0x1000, spins for
    /// about a million loop iterations (some fields), then scans out 800×240
    /// from 0x800 and idles. The program at 0x1000 makes the two pictures
    /// differ. Assembled as `WIDE_FIELD` is:
    ///
    /// ```text
    /// lui $17, 0xA440
    /// lui $8, 0x0080; ori $8, $8, 0x01C0; sw $8, 0x24($17)  # H_VIDEO: 320 pixels
    /// lui $8, 0x0025; ori $8, $8, 0x0205; sw $8, 0x28($17)  # V_VIDEO: 240 lines
    /// addiu $8, $0, 0x1000; sw $8, 0x04($17)            # ORIGIN 0x1000
    /// addiu $8, $0, 320; sw $8, 0x08($17)               # WIDTH 320
    /// addiu $8, $0, 0x400; sw $8, 0x30($17); sw $8, 0x34($17)  # 1:1 scales
    /// addiu $8, $0, 0x302; sw $8, 0x00($17)             # CTRL: RGBA5551
    /// lui $9, 0x0010
    /// spin: addiu $9, $9, -1; bne $9, $0, spin; nop
    /// lui $8, 0x0080; ori $8, $8, 0x03A0; sw $8, 0x24($17)  # H_VIDEO: 800 pixels
    /// addiu $8, $0, 0x0800; sw $8, 0x04($17)            # ORIGIN 0x800
    /// addiu $8, $0, 800; sw $8, 0x08($17)               # WIDTH 800
    /// idle: beq $0, $0, idle; nop
    /// ```
    const NARROW_THEN_WIDE: [u32; 29] = [
        0x3c11_a440,
        0x3c08_0080,
        0x3508_01c0,
        0xae28_0024,
        0x3c08_0025,
        0x3508_0205,
        0xae28_0028,
        0x2408_1000,
        0xae28_0004,
        0x2408_0140,
        0xae28_0008,
        0x2408_0400,
        0xae28_0030,
        0xae28_0034,
        0x2408_0302,
        0xae28_0000,
        0x3c09_0010,
        0x2529_ffff,
        0x1520_fffe,
        0x0000_0000,
        0x3c08_0080,
        0x3508_03a0,
        0xae28_0024,
        0x2408_0800,
        0xae28_0004,
        0x2408_0320,
        0xae28_0008,
        0x1000_ffff,
        0x0000_0000,
    ];

    #[test]
    fn a_refused_frame_leaves_the_last_presented_frame_intact_for_redraws() {
        let _instance = INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
        let narrow = (false, 320, 1280, MAX_WIDTH);

        // With dupes: 320-wide frames, then dupes with their geometry while
        // the frontend refuses the 800-wide ones.
        let (presented, _) = run_negotiating(&NARROW_THEN_WIDE, 12, false, true);
        let redrawn = REDRAWN.lock().unwrap().clone();
        let shown = presented.iter().take_while(|&&p| p == narrow).count();
        assert!(
            (1..presented.len() - 2).contains(&shown),
            "the program should present 320-wide frames, then be refused \
             800-wide ones for several fields: {presented:?}"
        );
        assert!(
            presented[shown..]
                .iter()
                .all(|&p| p == (true, 320, 1280, MAX_WIDTH)),
            "{presented:?}"
        );
        assert!(
            redrawn[shown..].iter().all(|&h| h == redrawn[shown - 1]),
            "the frontend's cached frame changed under a dupe"
        );

        // Without dupes: the last 320-wide frame is passed again, unchanged.
        let (presented, _) = run_negotiating(&NARROW_THEN_WIDE, 12, false, false);
        let redrawn = REDRAWN.lock().unwrap().clone();
        assert_eq!(presented, [narrow; 12]);
        assert!(
            redrawn.iter().all(|&h| h == redrawn[0]),
            "a refused frame replaced the presented one"
        );
    }

    static CAN_DUPE: AtomicBool = AtomicBool::new(false);
    /// Per presented frame: whether it was a dupe, its size, and whether
    /// every pixel was black.
    static FRAMES: Mutex<Vec<(bool, c_uint, c_uint, bool)>> = Mutex::new(Vec::new());

    unsafe extern "C" fn dupe_environment(command: c_uint, data: *mut c_void) -> bool {
        match command {
            sys::RETRO_ENVIRONMENT_GET_CAN_DUPE => {
                // SAFETY: the core passes a writable `bool`.
                unsafe { data.cast::<bool>().write(CAN_DUPE.load(Ordering::SeqCst)) };
                true
            }
            sys::RETRO_ENVIRONMENT_SET_PIXEL_FORMAT
            | sys::RETRO_ENVIRONMENT_SET_INPUT_DESCRIPTORS => true,
            _ => false,
        }
    }

    unsafe extern "C" fn recorded_video(
        data: *const c_void,
        width: c_uint,
        height: c_uint,
        pitch: usize,
    ) {
        let black = !data.is_null() && {
            // SAFETY: a non-null frame holds `height` rows of `pitch` bytes.
            let bytes =
                unsafe { core::slice::from_raw_parts(data.cast::<u8>(), pitch * height as usize) };
            bytes.iter().all(|&byte| byte == 0)
        };
        FRAMES
            .lock()
            .unwrap()
            .push((data.is_null(), width, height, black));
    }

    /// Run a program that never enables the VI for two fields.
    fn run_without_scanout(can_dupe: bool) -> Vec<(bool, c_uint, c_uint, bool)> {
        // idle: beq $0, $0, idle; nop
        let program: Vec<u8> = [0x1000_ffff_u32, 0]
            .iter()
            .flat_map(|w| w.to_be_bytes())
            .collect();
        CAN_DUPE.store(can_dupe, Ordering::SeqCst);
        FRAMES.lock().unwrap().clear();
        // SAFETY: a single-threaded test frontend calling the entry points in
        // the documented order with valid arguments.
        unsafe {
            retro_set_environment(Some(dupe_environment));
            retro_set_video_refresh(Some(recorded_video));
            retro_set_audio_sample_batch(Some(audio));
            retro_set_input_poll(Some(poll));
            retro_set_input_state(Some(input));
            retro_init();
            let game = sys::retro_game_info {
                path: core::ptr::null(),
                data: program.as_ptr().cast(),
                size: program.len(),
                meta: core::ptr::null(),
            };
            assert!(retro_load_game(&raw const game));
            retro_run();
            retro_run();
            retro_unload_game();
            retro_deinit();
        }
        FRAMES.lock().unwrap().clone()
    }

    #[test]
    fn a_field_without_a_new_scanout_is_a_dupe_where_the_frontend_allows_one() {
        let _instance = INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(
            run_without_scanout(true),
            [(true, BASE_WIDTH, BASE_HEIGHT, false); 2]
        );
        // Otherwise libretro still gets a frame each run: black, nominal size.
        assert_eq!(
            run_without_scanout(false),
            [(false, BASE_WIDTH, BASE_HEIGHT, true); 2]
        );
    }

    /// Per run: a hash of the presented pixels and of the PCM delivered.
    static OBSERVED: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());
    static RUN_PCM: Mutex<Vec<i16>> = Mutex::new(Vec::new());

    fn hash<T: std::hash::Hash>(value: &T) -> u64 {
        use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
        BuildHasherDefault::<DefaultHasher>::default().hash_one(value)
    }

    unsafe extern "C" fn hashing_video(
        data: *const c_void,
        width: c_uint,
        height: c_uint,
        pitch: usize,
    ) {
        if data.is_null() {
            // This frontend does not accept dupes: recorded as a frame no
            // field can match, so the comparison fails instead of aborting.
            OBSERVED.lock().unwrap().push((0, 0));
            return;
        }
        // SAFETY: the core passes `height` rows of `pitch` bytes.
        let bytes =
            unsafe { core::slice::from_raw_parts(data.cast::<u8>(), pitch * height as usize) };
        let pcm = std::mem::take(&mut *RUN_PCM.lock().unwrap());
        OBSERVED
            .lock()
            .unwrap()
            .push((hash(&(width, height, bytes)), hash(&pcm)));
    }

    unsafe extern "C" fn collecting_audio(data: *const i16, frames: usize) -> usize {
        // SAFETY: the core passes `frames` interleaved stereo frames.
        let samples = unsafe { core::slice::from_raw_parts(data, frames * 2) };
        RUN_PCM.lock().unwrap().extend_from_slice(samples);
        frames
    }

    /// Run the core `fields` times; what each run presented and delivered.
    fn observe(fields: usize) -> Vec<(u64, u64)> {
        OBSERVED.lock().unwrap().clear();
        for _ in 0..fields {
            // SAFETY: test frontend, content loaded.
            unsafe { retro_run() };
        }
        OBSERVED.lock().unwrap().clone()
    }

    #[test]
    fn reset_and_state_load_through_the_entry_points_repeat_the_same_fields() {
        let _instance = INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
        RUN_PCM.lock().unwrap().clear();
        // SAFETY: a single-threaded test frontend calling the entry points in
        // the documented order with valid arguments.
        unsafe {
            retro_set_environment(Some(dupe_environment));
            CAN_DUPE.store(false, Ordering::SeqCst);
            retro_set_video_refresh(Some(hashing_video));
            retro_set_audio_sample_batch(Some(collecting_audio));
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
        }
        let fresh = observe(4);
        // Not vacuous: the fixture delivers PCM, a different stretch of its
        // square wave each field. (Its picture changes only with input.)
        assert!(
            fresh
                .iter()
                .all(|(_, pcm)| *pcm != hash(&Vec::<i16>::new()))
        );
        assert_ne!(fresh[0].1, fresh[1].1);

        // SAFETY: as above.
        unsafe { retro_reset() };
        assert_eq!(observe(4), fresh, "after retro_reset");

        // SAFETY: as above.
        let mut state = vec![0; unsafe { retro_serialize_size() }];
        // SAFETY: as above.
        unsafe { retro_reset() };
        observe(1);
        // SAFETY: as above; `state` is a writable buffer of the size the core
        // asks for.
        assert!(unsafe { retro_serialize(state.as_mut_ptr().cast(), state.len()) });
        let continuation = observe(3);
        assert_eq!(continuation, fresh[1..], "the continuation of a reset run");
        // SAFETY: as above; `state` holds what the core serialized.
        assert!(unsafe { retro_unserialize(state.as_ptr().cast(), state.len()) });
        assert_eq!(observe(3), continuation, "after retro_unserialize");
        // SAFETY: as above.
        unsafe {
            retro_unload_game();
            retro_deinit();
        }
    }

    #[test]
    fn frontend_callbacks_may_reenter_the_core() {
        let _instance = INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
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
