// SPDX-License-Identifier: GPL-3.0-or-later

//! Linux uinput ABI. Values follow linux/input-event-codes.h, input.h
//! and uinput.h. libc supplies native layouts and ioctl encodings.

use super::feedback::{FF_RUMBLE, Feedback, nonzero_play};
use anyhow::{Context, Result, bail, ensure};
use pinch64_control::Deadline;
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{Access, access},
};
use std::{
    ffi::CStr,
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind, Write},
    mem::{offset_of, size_of},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

pub const NAME: &str = "Pinch64 virtual Xbox 360 pad";
pub const VENDOR: u16 = 0x045e;
pub const PRODUCT: u16 = 0x028e;
pub const UINPUT: &str = "/dev/uinput";

const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
const EV_FF: u16 = 0x15;
const EV_UINPUT: u16 = 0x101;

pub const A: u16 = 0x130;
pub const B: u16 = 0x131;
pub const X: u16 = 0x133;
pub const Y: u16 = 0x134;
pub const TL: u16 = 0x136;
pub const TR: u16 = 0x137;
pub const SELECT: u16 = 0x13a;
pub const START: u16 = 0x13b;
// Include Mode and both stick buttons even when not pressed.
const KEYS: [u16; 11] = [A, B, X, Y, TL, TR, SELECT, START, 0x13c, 0x13d, 0x13e];
pub const ABS_X: u16 = 0;
pub const ABS_Y: u16 = 1;
pub const ABS_Z: u16 = 2;
pub const ABS_RX: u16 = 3;
pub const ABS_RY: u16 = 4;
pub const ABS_RZ: u16 = 5;
pub const HAT_X: u16 = 0x10;
pub const HAT_Y: u16 = 0x11;
const AXES: [(u16, i32, i32); 8] = [
    (ABS_X, -32768, 32767),
    (ABS_Y, -32768, 32767),
    (ABS_RX, -32768, 32767),
    (ABS_RY, -32768, 32767),
    (ABS_Z, 0, 255),
    (ABS_RZ, 0, 255),
    (HAT_X, -1, 1),
    (HAT_Y, -1, 1),
];

pub type Changes = &'static [(u16, i32)];
type State = [i32; KEYS.len() + AXES.len()];

const U: u32 = b'U' as u32;
const CREATE: libc::Ioctl = libc::_IO(U, 1);
const DESTROY: libc::Ioctl = libc::_IO(U, 2);
const SYSNAME: libc::Ioctl = libc::_IOR::<[u8; 64]>(U, 44);
const BEGIN_UPLOAD: libc::Ioctl = libc::_IOWR::<libc::uinput_ff_upload>(U, 200);
const END_UPLOAD: libc::Ioctl = libc::_IOW::<libc::uinput_ff_upload>(U, 201);
const BEGIN_ERASE: libc::Ioctl = libc::_IOWR::<libc::uinput_ff_erase>(U, 202);
const END_ERASE: libc::Ioctl = libc::_IOW::<libc::uinput_ff_erase>(U, 203);

fn check(ret: i32) -> io::Result<()> {
    if ret < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn setup(name: &str) -> Result<libc::uinput_user_dev> {
    ensure!(
        name.len() < libc::UINPUT_MAX_NAME_SIZE,
        "gamepad name too long"
    );
    // SAFETY: the legacy setup consists solely of integers. Keep fuzz
    // and flat zero so the diagnostic sends the requested axis values.
    let mut device: libc::uinput_user_dev = unsafe { std::mem::zeroed() };
    for (dst, src) in device.name.iter_mut().zip(name.bytes()) {
        *dst = src as libc::c_char;
    }
    device.id = libc::input_id {
        bustype: 3,
        vendor: VENDOR,
        product: PRODUCT,
        version: 0x0114,
    };
    device.ff_effects_max = 16;
    for (axis, low, high) in AXES {
        device.absmin[axis as usize] = low;
        device.absmax[axis as usize] = high;
    }
    Ok(device)
}

fn create(name: &str) -> Result<File> {
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(UINPUT)
        .context("cannot open /dev/uinput, run cargo xtask vpad check")?;
    let fd = file.as_raw_fd();
    let set = |number, bit: u16| {
        // SAFETY: UI_SET_{EV,KEY,ABS,FF}BIT take an integer by value.
        check(unsafe { libc::ioctl(fd, libc::_IOW::<i32>(U, number), i32::from(bit)) })
    };
    for kind in [EV_KEY, EV_ABS, EV_FF] {
        set(100, kind)?;
    }
    for key in KEYS {
        set(101, key)?;
    }
    for (axis, ..) in AXES {
        set(103, axis)?;
    }
    set(107, FF_RUMBLE)?;

    let setup = setup(name)?;
    // SAFETY: the repr(C) struct has no padding, as verified by the sum
    // of its fields. The kernel reads the initialized bytes in one write.
    const {
        assert!(size_of::<libc::uinput_user_dev>() == 80 + 4 * 2 + 4 + 4 * 64 * 4);
    }
    let bytes = unsafe {
        std::slice::from_raw_parts(
            (&raw const setup).cast(),
            size_of::<libc::uinput_user_dev>(),
        )
    };
    ensure!(
        file.write(bytes)? == bytes.len(),
        "incomplete gamepad setup"
    );
    // SAFETY: UI_DEV_CREATE takes no operand.
    check(unsafe { libc::ioctl(fd, CREATE) })?;
    Ok(file)
}

fn event(kind: u16, code: u16, value: i32) -> libc::input_event {
    // SAFETY: input_event contains only integer fields. The kernel
    // supplies its own timestamp.
    let mut e: libc::input_event = unsafe { std::mem::zeroed() };
    e.type_ = kind;
    e.code = code;
    e.value = value;
    e
}

fn events(state: &mut State, changes: Changes) -> Vec<libc::input_event> {
    let mut events = Vec::new();
    let keys = KEYS.map(|code| (EV_KEY, code));
    let axes = AXES.map(|(code, ..)| (EV_ABS, code));
    for (current, (kind, code)) in state.iter_mut().zip(keys.into_iter().chain(axes)) {
        let target = changes
            .iter()
            .find(|(c, _)| *c == code)
            .map_or(0, |(_, v)| *v);
        if *current != target {
            events.push(event(kind, code, target));
            *current = target;
        }
    }
    events.push(event(0, 0, 0)); // EV_SYN / SYN_REPORT
    events
}

fn handle(file: &File, event: &libc::input_event, feedback: &Mutex<Feedback>) -> Result<()> {
    let fd = file.as_raw_fd();
    match (event.type_, event.code) {
        (EV_UINPUT, 1) => {
            // SAFETY: UI_BEGIN_FF_UPLOAD reads the request ID and writes
            // the two effects into this native, integer-only structure.
            let mut upload: libc::uinput_ff_upload = unsafe { std::mem::zeroed() };
            upload.request_id = event.value as u32;
            check(unsafe { libc::ioctl(fd, BEGIN_UPLOAD, &raw mut upload) })?;
            upload.retval = if feedback.lock().unwrap().upload(&upload.effect) {
                0
            } else {
                -libc::EINVAL
            };
            // SAFETY: UI_END_FF_UPLOAD reads the completed structure.
            check(unsafe { libc::ioctl(fd, END_UPLOAD, &raw const upload) })?;
        }
        (EV_UINPUT, 2) => {
            let mut erase = libc::uinput_ff_erase {
                request_id: event.value as u32,
                retval: 0,
                effect_id: 0,
            };
            // SAFETY: the request and response use the native erase
            // structure and the kernel retains no pointer after either call.
            check(unsafe { libc::ioctl(fd, BEGIN_ERASE, &raw mut erase) })?;
            feedback.lock().unwrap().erase(erase.effect_id as i32);
            check(unsafe { libc::ioctl(fd, END_ERASE, &raw const erase) })?;
        }
        (EV_FF, id) => feedback.lock().unwrap().play(id.into(), event.value),
        _ => {}
    }
    Ok(())
}

fn serve(file: File, feedback: &Mutex<Feedback>, done: &AtomicBool) -> Result<()> {
    let timeout = Timespec {
        tv_sec: 0,
        tv_nsec: 50_000_000,
    };
    let mut fds = [PollFd::new(&file, PollFlags::IN)];
    let mut batch = [event(0, 0, 0); 64];
    while !done.load(Ordering::Relaxed) {
        match poll(&mut fds, Some(&timeout)) {
            Ok(0) | Err(rustix::io::Errno::INTR) => continue,
            result => result?,
        };
        // SAFETY: batch has room for 64 native events. Every field is
        // integer-valued. Only read back complete events the kernel wrote.
        let n = unsafe {
            libc::read(
                file.as_raw_fd(),
                batch.as_mut_ptr().cast(),
                size_of_val(&batch),
            )
        };
        if n < 0 {
            let err = io::Error::last_os_error();
            if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) {
                continue;
            }
            return Err(err.into());
        }
        let width = size_of::<libc::input_event>();
        ensure!(
            n > 0 && (n as usize).is_multiple_of(width),
            "incomplete uinput events"
        );
        for event in &batch[..n as usize / width] {
            handle(&file, event, feedback)?;
        }
    }
    Ok(())
}

/// Operations the port checks need from each OS-visible device. Tests
/// supply synthetic nodes and presses without opening any device files.
pub trait Gamepad: Sized {
    fn open(name: String) -> Result<Self>;
    fn name(&self) -> &str;
    fn event_node(&self, stop: &AtomicBool) -> Result<String>;
    fn set(&mut self, changes: Changes) -> Result<()>;
    fn played(&self) -> bool;
    fn close(&mut self) -> Result<()>;
}

pub struct Pad {
    pub name: String,
    file: Option<File>,
    state: State,
    feedback: Arc<Mutex<Feedback>>,
    done: Arc<AtomicBool>,
    worker: Option<JoinHandle<Result<()>>>,
    pub error: Option<String>,
}

impl Pad {
    pub fn serving(&self) -> bool {
        self.worker.as_ref().is_some_and(|w| !w.is_finished())
    }
    pub fn feedback(&self) -> MutexGuard<'_, Feedback> {
        // Preserve the last complete requests even if the worker panicked.
        self.feedback.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Gamepad for Pad {
    fn name(&self) -> &str {
        &self.name
    }
    fn played(&self) -> bool {
        self.feedback()
            .log
            .iter()
            .any(|(_, entry)| nonzero_play(entry))
    }
    fn open(name: String) -> Result<Self> {
        let file = create(&name)?;
        let reader = file.try_clone()?;
        let feedback = Arc::new(Mutex::new(Feedback::default()));
        let done = Arc::new(AtomicBool::new(false));
        let worker = {
            let (feedback, done) = (Arc::clone(&feedback), Arc::clone(&done));
            thread::Builder::new().spawn(move || serve(reader, &feedback, &done))?
        };
        Ok(Self {
            name,
            file: Some(file),
            state: State::default(),
            feedback,
            done,
            worker: Some(worker),
            error: None,
        })
    }

    fn event_node(&self, stop: &AtomicBool) -> Result<String> {
        let fd = self.file.as_ref().context("pad closed")?.as_raw_fd();
        let mut bytes = [0u8; 64];
        // SAFETY: UI_GET_SYSNAME is sized for the entire buffer.
        check(unsafe { libc::ioctl(fd, SYSNAME, bytes.as_mut_ptr()) })?;
        let name = CStr::from_bytes_until_nul(&bytes)?.to_str()?;
        let dir = Path::new("/sys/devices/virtual/input").join(name);
        let deadline = Deadline::after(Duration::from_secs(10))?.cancellable(stop);
        loop {
            deadline
                .remaining()
                .context("waiting for a usable gamepad event node")?;
            if let Ok(entries) = fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    let node = entry.file_name();
                    if node.as_encoded_bytes().starts_with(b"event") {
                        let path = Path::new("/dev/input").join(node);
                        // udev may still be assigning permissions when the
                        // node first appears. SDL needs write access for FF.
                        if access(&path, Access::READ_OK | Access::WRITE_OK).is_ok() {
                            return Ok(path.to_string_lossy().into_owned());
                        }
                    }
                }
            }
            deadline
                .pause(Duration::from_millis(50))
                .context("waiting for gamepad event node")?;
        }
    }

    fn set(&mut self, changes: Changes) -> Result<()> {
        let file = self.file.as_ref().context("pad closed")?;
        let mut next = self.state;
        let events = events(&mut next, changes);
        let len = size_of_val(events.as_slice());
        // SAFETY: the native input_event records are initialized and laid
        // out consecutively. The last 8 bytes are type, code and value.
        const {
            assert!(offset_of!(libc::input_event, type_) + 8 == size_of::<libc::input_event>());
        }
        let written = unsafe { libc::write(file.as_raw_fd(), events.as_ptr().cast(), len) };
        if written < 0 {
            return Err(io::Error::last_os_error().into());
        }
        ensure!(written as usize == len, "incomplete pad state");
        self.state = next;
        Ok(())
    }

    fn close(&mut self) -> Result<()> {
        let Some(file) = self.file.take() else {
            return Ok(());
        };
        self.done.store(true, Ordering::Relaxed);
        self.error = match self.worker.take().unwrap().join() {
            Ok(Ok(())) => None,
            Ok(Err(error)) => Some(format!("{error:#}")),
            Err(_) => Some("feedback worker panicked".to_owned()),
        };
        // SAFETY: UI_DEV_DESTROY takes no operand. The worker's duplicate
        // descriptor is closed, and this last descriptor drops on error too.
        check(unsafe { libc::ioctl(file.as_raw_fd(), DESTROY) })?;
        if let Some(error) = &self.error {
            bail!("force-feedback thread failed: {error}");
        }
        Ok(())
    }
}

impl Drop for Pad {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xpad_layout_and_complete_state_changes_end_in_a_single_syn() -> Result<()> {
        let dev = setup(NAME)?;
        assert_eq!(
            (
                dev.id.bustype,
                dev.id.vendor,
                dev.id.product,
                dev.id.version
            ),
            (3, 0x045e, 0x028e, 0x114)
        );
        assert_eq!(dev.ff_effects_max, 16);
        assert_eq!((dev.absmin[1], dev.absmax[1]), (-32768, 32767));
        assert_eq!((dev.absmin[2], dev.absmax[2]), (0, 255));
        assert_eq!((dev.absmin[17], dev.absmax[17]), (-1, 1));
        let mut state = State::default();
        let mut emit = |buttons| {
            events(&mut state, buttons)
                .into_iter()
                .map(|e| (e.type_, e.code, e.value))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            emit(&[(A, 1), (ABS_Y, -2000)]),
            [(1, 0x130, 1), (3, 1, -2000), (0, 0, 0)]
        );
        assert_eq!(emit(&[(A, 1), (ABS_Y, -2000)]), [(0, 0, 0)]);
        assert_eq!(
            emit(&[(HAT_X, 1)]),
            [(1, 0x130, 0), (3, 1, 0), (3, 16, 1), (0, 0, 0)]
        );
        assert_eq!(emit(&[]), [(3, 16, 0), (0, 0, 0)]);
        Ok(())
    }

    #[test]
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    fn x86_64_linux_uapi_numbers_and_sizes() {
        assert_eq!(size_of::<libc::input_event>(), 24);
        assert_eq!(size_of::<libc::uinput_ff_upload>(), 104);
        assert_eq!(size_of::<libc::uinput_ff_erase>(), 12);
        assert_eq!(
            [
                CREATE,
                DESTROY,
                SYSNAME,
                BEGIN_UPLOAD,
                END_UPLOAD,
                BEGIN_ERASE,
                END_ERASE
            ]
            .map(|x| x as u32),
            [
                0x5501, 0x5502, 0x8040552c, 0xc06855c8, 0x406855c9, 0xc00c55ca, 0x400c55cb
            ]
        );
    }
}
