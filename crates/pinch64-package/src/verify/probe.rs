// SPDX-License-Identifier: GPL-3.0-or-later
//! Minimal independent libretro frontend. Run in a child to bound execution
//! and let process exit release the library before deleting the extracted DLL.

use crate::guest;
use anyhow::{Context, Result, ensure};
use libloading::Library;
use std::{
    ffi::{CStr, CString, c_char, c_void},
    fs,
    path::{Path, PathBuf},
    ptr,
    sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
};

#[derive(clap::Args)]
pub struct Probe {
    library: PathBuf,
    commit: String,
    #[arg(long, value_enum)]
    boot: Option<Boot>,
}

#[derive(clap::ValueEnum, Clone, Copy, PartialEq, Eq)]
pub(super) enum Boot {
    Save,
    Picture,
}

impl Boot {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Save => "save",
            Self::Picture => "picture",
        }
    }
}

#[repr(C)]
struct SystemInfo {
    name: *const c_char,
    version: *const c_char,
    extensions: *const c_char,
    need_fullpath: bool,
    block_extract: bool,
}

#[repr(C)]
struct GameInfo {
    path: *const c_char,
    data: *const c_void,
    size: usize,
    meta: *const c_char,
}

static FORMAT: AtomicU32 = AtomicU32::new(0);
static FRAMES: AtomicU32 = AtomicU32::new(0);
static LAST_RED: AtomicBool = AtomicBool::new(false);

extern "C" fn environment(command: u32, data: *mut c_void) -> bool {
    // SET_PIXEL_FORMAT is the only supported request. No hardware renderer,
    // core options, or logging interface are provided.
    if command == 10 && !data.is_null() {
        // SAFETY: libretro passes a pointer to a retro_pixel_format enum.
        FORMAT.store(unsafe { data.cast::<u32>().read_unaligned() }, Relaxed);
        true
    } else {
        false
    }
}

fn is_red(format: u32, pixel: u32) -> bool {
    let [r, g, b] = match format {
        1 => [(pixel >> 16) & 255, (pixel >> 8) & 255, pixel & 255], // XRGB8888
        2 => [
            ((pixel >> 11) & 31) << 3,
            ((pixel >> 5) & 63) << 2,
            (pixel & 31) << 3,
        ], // RGB565
        _ => return false,
    };
    r >= 0xF0 && g <= 0x10 && b <= 0x10
}

extern "C" fn video(data: *const c_void, width: u32, height: u32, pitch: usize) {
    if data.is_null() || data.addr() == usize::MAX || width == 0 || height == 0 {
        return;
    }
    let format = FORMAT.load(Relaxed);
    let bytes = if format == 1 { 4 } else { 2 };
    if pitch < (width as usize) * bytes
        || pitch
            .checked_mul(height as usize)
            .is_none_or(|size| size > isize::MAX as usize)
    {
        return;
    }
    let offset = (height as usize / 2) * pitch + (width as usize / 2) * bytes;
    // SAFETY: a software frame has height rows with pitch bytes, valid for the
    // duration of this callback. The center sample lies within the row.
    let pixel = unsafe {
        let center = data.cast::<u8>().add(offset);
        if bytes == 4 {
            center.cast::<u32>().read_unaligned()
        } else {
            center.cast::<u16>().read_unaligned().into()
        }
    };
    LAST_RED.store(is_red(format, pixel), Relaxed);
    FRAMES.fetch_add(1, Relaxed);
}
extern "C" fn audio(_data: *const i16, frames: usize) -> usize {
    frames
}
extern "C" fn poll() {}
extern "C" fn input(_: u32, _: u32, _: u32, _: u32) -> i16 {
    0
}

type Void = unsafe extern "C" fn();
type Environment = extern "C" fn(u32, *mut c_void) -> bool;
type Video = extern "C" fn(*const c_void, u32, u32, usize);
type Audio = extern "C" fn(*const i16, usize) -> usize;
type Input = extern "C" fn(u32, u32, u32, u32) -> i16;

impl Probe {
    pub fn run(self) -> Result<()> {
        ensure!(
            pinch64_ci::valid_sha(&self.commit),
            "invalid package revision"
        );
        // SAFETY: explicit opt-in to loading the locally built core, using
        // libretro.h entry points. Keep it mapped for all thread-local cleanup.
        let dll = Box::leak(Box::new(unsafe { Library::new(&self.library) }?));
        if let Some(mode) = self.boot {
            return boot(dll, mode);
        }
        let mut info = SystemInfo {
            name: ptr::null(),
            version: ptr::null(),
            extensions: ptr::null(),
            need_fullpath: false,
            block_extract: false,
        };
        // SAFETY: the v1 ABI requires get_system_info to initialize the three
        // static NUL-terminated strings. The output buffer has C layout.
        unsafe {
            let version = dll.get::<unsafe extern "C" fn() -> u32>(b"retro_api_version")?;
            ensure!(version() == 1, "unexpected libretro API version");
            dll.get::<unsafe extern "C" fn(*mut SystemInfo)>(b"retro_get_system_info")?(&mut info);
            ensure!(
                !info.name.is_null() && !info.version.is_null() && !info.extensions.is_null(),
                "missing system info"
            );
            ensure!(
                CStr::from_ptr(info.name) == c"Pinch64"
                    && CStr::from_ptr(info.extensions) == c"z64|n64|v64|bin|ndd|d64|m3u",
                "unexpected libretro system info"
            );
            let version = CStr::from_ptr(info.version).to_str()?;
            ensure!(
                version
                    .split_once(' ')
                    .is_some_and(|(_, rev)| rev == &self.commit[..12]),
                "core version {version} does not name the package commit"
            );
        }
        Ok(())
    }
}

fn boot(dll: &Library, mode: Boot) -> Result<()> {
    const SRAM: usize = 0x800 + 4 * 0x8000; // after EEPROM and four Controller Paks
    let bytes = guest::image();
    let rom = std::env::current_dir()?.join("boot.z64");
    fs::write(&rom, &bytes)?;
    let name = CString::new(Path::new(&rom).to_str().context("non-UTF-8 guest path")?)?;
    let game = GameInfo {
        path: name.as_ptr(),
        data: bytes.as_ptr().cast(),
        size: bytes.len(),
        meta: ptr::null(),
    };
    // SAFETY: signatures and callback lifetimes follow libretro.h. The
    // cartridge and name live until unload_game. Memory is sampled while
    // the core owns it, immediately after its size and address are checked.
    let saved = unsafe {
        let init = dll.get::<Void>(b"retro_init")?;
        let deinit = dll.get::<Void>(b"retro_deinit")?;
        let run = dll.get::<Void>(b"retro_run")?;
        let load = dll.get::<unsafe extern "C" fn(*const GameInfo) -> bool>(b"retro_load_game")?;
        let unload = dll.get::<Void>(b"retro_unload_game")?;
        let size = dll.get::<unsafe extern "C" fn(u32) -> usize>(b"retro_get_memory_size")?;
        let memory = dll.get::<unsafe extern "C" fn(u32) -> *const u8>(b"retro_get_memory_data")?;
        dll.get::<unsafe extern "C" fn(Environment)>(b"retro_set_environment")?(environment);
        dll.get::<unsafe extern "C" fn(Video)>(b"retro_set_video_refresh")?(video);
        dll.get::<unsafe extern "C" fn(Audio)>(b"retro_set_audio_sample_batch")?(audio);
        dll.get::<unsafe extern "C" fn(extern "C" fn())>(b"retro_set_input_poll")?(poll);
        dll.get::<unsafe extern "C" fn(Input)>(b"retro_set_input_state")?(input);
        init();
        if !load(&game) {
            deinit();
            anyhow::bail!("core failed to load boot guest");
        }
        for _ in 0..120 {
            run();
        }
        let len = size(0);
        let ptr = memory(0);
        let saved = len >= SRAM + 4
            && !ptr.is_null()
            && ptr.add(SRAM).cast::<u32>().read_unaligned() == guest::SAVED;
        unload();
        deinit();
        saved
    };
    ensure!(saved, "missing guest word in SRAM");
    let frames = FRAMES.load(Relaxed);
    ensure!(frames > 0, "core delivered no frames");
    ensure!(
        mode != Boot::Picture || LAST_RED.load(Relaxed),
        "expected red guest picture"
    );
    println!(
        "Booted with the saved word and {frames} frames. Checked {}.",
        mode.name()
    );
    Ok(())
}

#[test]
fn red_center_uses_the_negotiated_pixel_format() {
    assert!(is_red(1, 0xFF0000));
    assert!(is_red(2, 0xF800));
    assert!(!is_red(0, 0xF800));
    assert!(!is_red(1, 0xFF00FF));
}
