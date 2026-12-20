// SPDX-License-Identifier: GPL-3.0-or-later

//! The 64DD: its IPL from the frontend's system directory, and the disks a
//! frontend swaps through libretro's extended disk control interface.
//!
//! The frontend lists disks by index and swaps one in by opening the tray,
//! selecting an index and closing it again. Opening the tray takes the disk
//! out of the drive between requests, as its eject button would; the list
//! keeps that disk with what the guest wrote to it, so closing the tray on it
//! again puts it back as the guest left it. Disk writes last for the session
//! and its states only: nothing writes them to a file.
//!
//! The callbacks run between entry points, on the frontend's thread, and
//! take the frontend lock like any entry point. They call no frontend
//! callback while holding it: `replace_image_index` logs a refused disk
//! before taking it.

use core::ffi::{CStr, c_char, c_uint};
use std::ffi::CString;
use std::path::{Path, PathBuf};

use pinch64_core::{
    DISK_DRIVE_IPL_BYTES, DISK_DUMP_MAX_BYTES, DISK_IMAGE_BYTES, DiskDriveIpl, DiskImage,
    DiskRegion, MAME_DISK_IMAGE_BYTES,
};

use super::{Content, frontend, warn_text};
use crate::sys;

/// Content extensions of 64DD disk images.
const EXTENSIONS: [&[u8]; 2] = [b"ndd", b"d64"];

/// Whether content is a 64DD disk image: its path names one, or it has the
/// size of an NDD or MAME dump. A D64 image has no fixed size, so it needs
/// its extension.
pub(super) fn is_disk(path: Option<&CStr>, bytes: &[u8]) -> bool {
    let named = path
        .and_then(|path| path.to_bytes().rsplit(|&byte| byte == b'.').next())
        .is_some_and(|extension| {
            EXTENSIONS
                .iter()
                .any(|disk| extension.eq_ignore_ascii_case(disk))
        });
    named || [DISK_IMAGE_BYTES, MAME_DISK_IMAGE_BYTES].contains(&bytes.len())
}

/// The IPL file names for disks of `region` in the system directory.
/// ParaLLEl-N64 reads the Japanese retail IPL as `64DD_IPL.bin`, the IPL
/// every retail disk sold in Japan needs.
fn ipl_name(region: DiskRegion) -> &'static str {
    match region {
        DiskRegion::Japan => "64DD_IPL.bin",
        DiskRegion::Usa => "64DD_IPL_US.bin",
        DiskRegion::Development => "64DD_IPL_DEV.bin",
    }
}

fn region_name(region: DiskRegion) -> &'static str {
    match region {
        DiskRegion::Japan => "Japanese retail",
        DiskRegion::Usa => "US retail",
        DiskRegion::Development => "development",
    }
}

/// Read the IPL for `disk` from `system`, the frontend's system directory.
/// Returns the IPL and its path, or a sentence for the player.
pub(super) fn read_ipl(
    system: Option<&Path>,
    disk: &DiskImage,
) -> Result<(DiskDriveIpl, PathBuf), String> {
    let region = disk.region();
    let name = ipl_name(region);
    let missing = || {
        format!(
            "this {} disk needs the 64DD IPL as {name} in the frontend's system directory",
            region_name(region)
        )
    };
    let path = system.ok_or_else(missing)?.join(name);
    let bytes = match read_bounded(&path, DISK_DRIVE_IPL_BYTES) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err(missing()),
        Err(error) => return Err(format!("64DD IPL {}: {error}", path.display())),
    };
    DiskDriveIpl::new(bytes.into())
        .map(|ipl| (ipl, path.clone()))
        .map_err(|error| format!("64DD IPL {}: {error}", path.display()))
}

/// A frontend's path as a host path: its bytes on Unix, and UTF-8, as
/// RetroArch passes, elsewhere.
pub(super) fn path_of(path: &CStr) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(std::ffi::OsStr::from_bytes(path.to_bytes()))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(&*path.to_string_lossy())
    }
}

/// Read at most one byte more than `limit`, so an oversized file is refused
/// by the parser without reading all of it.
fn read_bounded(path: &Path, limit: usize) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// One disk the frontend listed.
pub(super) struct Disk {
    path: Option<CString>,
    label: CString,
    image: DiskImage,
}

impl Disk {
    /// A disk read from `bytes`, the content at `path`.
    pub(super) fn new(bytes: &[u8], path: Option<&CStr>) -> Result<Self, String> {
        let image = DiskImage::from_dump(bytes).map_err(|error| format!("disk image: {error}"))?;
        let label = path
            .and_then(|path| {
                path_of(path)
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| "64DD disk".to_owned());
        Ok(Self {
            path: path.map(CStr::to_owned),
            label: CString::new(label).unwrap_or_default(),
            image,
        })
    }

    pub(super) fn image(&self) -> &DiskImage {
        &self.image
    }

    pub(super) fn label(&self) -> std::borrow::Cow<'_, str> {
        self.label.to_string_lossy()
    }
}

/// The frontend's disk list and the tray.
pub(super) struct Disks {
    /// `None` for an index added but not yet given a disk.
    disks: Vec<Option<Disk>>,
    /// The selected disk; `disks.len()` or more for none.
    index: usize,
    ejected: bool,
}

impl Disks {
    /// The list with `first`, which is in the drive.
    pub(super) fn new(first: Disk) -> Self {
        Self {
            disks: vec![Some(first)],
            index: 0,
            ejected: false,
        }
    }

    fn selected(&self) -> Option<&Disk> {
        self.disks.get(self.index).and_then(Option::as_ref)
    }
}

/// Run `action` on the loaded content's disks and session, or return
/// `otherwise` without a drive.
fn with_disks<T>(
    otherwise: T,
    action: impl FnOnce(&mut Disks, &mut pinch64_host::CartridgeSession) -> T,
) -> T {
    let mut state = frontend();
    match state.content.as_mut() {
        Some(Content::Cartridge(cartridge)) => match cartridge.disks.as_mut() {
            Some(disks) => action(disks, &mut cartridge.session),
            None => otherwise,
        },
        _ => otherwise,
    }
}

unsafe extern "C" fn set_eject_state(ejected: bool) -> bool {
    with_disks(false, |disks, session| {
        if disks.ejected == ejected {
            return true;
        }
        if ejected {
            if let Some(disk) = disks.disks.get_mut(disks.index).and_then(Option::as_mut) {
                // `None` after a halt: the disk stays in.
                let Some((bytes, _)) = session.eject_disk() else {
                    return false;
                };
                disk.image = DiskImage::new(bytes.into())
                    .expect("an ejected disk is the NDD dump of a valid disk");
            }
        } else if let Some(disk) = disks.selected()
            && !session.insert_disk(disk.image.clone())
        {
            return false;
        }
        disks.ejected = ejected;
        true
    })
}

unsafe extern "C" fn get_eject_state() -> bool {
    with_disks(false, |disks, _| disks.ejected)
}

unsafe extern "C" fn get_image_index() -> c_uint {
    with_disks(0, |disks, _| {
        c_uint::try_from(disks.index.min(disks.disks.len())).unwrap_or(c_uint::MAX)
    })
}

unsafe extern "C" fn set_image_index(index: c_uint) -> bool {
    with_disks(false, |disks, _| {
        let index = index as usize;
        // An added index cannot be used until it has a disk.
        if !disks.ejected || disks.disks.get(index).is_some_and(Option::is_none) {
            return false;
        }
        disks.index = index.min(disks.disks.len());
        true
    })
}

unsafe extern "C" fn get_num_images() -> c_uint {
    with_disks(0, |disks, _| {
        c_uint::try_from(disks.disks.len()).unwrap_or(c_uint::MAX)
    })
}

/// A disk from `info`, as `retro_load_game` content: its bytes when the
/// frontend passes them, else the file at its path.
///
/// # Safety
///
/// `info` is null or a readable `retro_game_info` whose `data` is readable
/// for `size` bytes and whose `path` is null or NUL-terminated.
unsafe fn disk_from(info: &sys::retro_game_info) -> Result<Disk, String> {
    // SAFETY: as the caller promises.
    let path = (!info.path.is_null()).then(|| unsafe { CStr::from_ptr(info.path) });
    if !info.data.is_null() {
        // SAFETY: as the caller promises.
        let bytes = unsafe { core::slice::from_raw_parts(info.data.cast::<u8>(), info.size) };
        return Disk::new(bytes, path);
    }
    let path = path.ok_or("the frontend named no disk image")?;
    let file = path_of(path);
    let bytes = read_bounded(&file, DISK_DUMP_MAX_BYTES)
        .map_err(|error| format!("{}: {error}", file.display()))?;
    Disk::new(&bytes, Some(path))
}

unsafe extern "C" fn replace_image_index(index: c_uint, info: *const sys::retro_game_info) -> bool {
    let index = index as usize;
    // SAFETY: libretro gives `info` the requirements of `retro_load_game`'s.
    let replacement = match unsafe { info.as_ref() } {
        // SAFETY: as above.
        Some(info) => match unsafe { disk_from(info) } {
            Ok(disk) => Some(disk),
            Err(error) => {
                warn_text(&format!("Pinch64: the disk was not added: {error}\n"));
                return false;
            }
        },
        None => None,
    };
    with_disks(false, |disks, _| {
        if !disks.ejected || index >= disks.disks.len() {
            return false;
        }
        match replacement {
            Some(disk) => disks.disks[index] = Some(disk),
            None => {
                disks.disks.remove(index);
                if disks.index == index {
                    disks.index = disks.disks.len();
                } else if disks.index > index {
                    disks.index -= 1;
                }
            }
        }
        true
    })
}

unsafe extern "C" fn add_image_index() -> bool {
    with_disks(false, |disks, _| {
        // An index past the list means no disk, and stays so.
        if disks.index >= disks.disks.len() {
            disks.index += 1;
        }
        disks.disks.push(None);
        true
    })
}

/// Copy `text` with its NUL into `s`, if it fits in `len` bytes.
///
/// # Safety
///
/// `s` is writable for `len` bytes.
unsafe fn copy_out(text: &CStr, s: *mut c_char, len: usize) -> bool {
    let bytes = text.to_bytes_with_nul();
    if s.is_null() || bytes.len() > len {
        return false;
    }
    // SAFETY: `s` is writable for `len` bytes, at least `bytes.len()`, and
    // cannot overlap the core's string.
    unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr().cast::<c_char>(), s, bytes.len()) };
    true
}

unsafe extern "C" fn get_image_path(index: c_uint, s: *mut c_char, len: usize) -> bool {
    with_disks(false, |disks, _| {
        match disks.disks.get(index as usize).and_then(Option::as_ref) {
            // SAFETY: the frontend passes `s` writable for `len` bytes.
            Some(Disk {
                path: Some(path), ..
            }) => unsafe { copy_out(path, s, len) },
            _ => false,
        }
    })
}

unsafe extern "C" fn get_image_label(index: c_uint, s: *mut c_char, len: usize) -> bool {
    with_disks(false, |disks, _| {
        match disks.disks.get(index as usize).and_then(Option::as_ref) {
            // SAFETY: the frontend passes `s` writable for `len` bytes.
            Some(disk) => unsafe { copy_out(&disk.label, s, len) },
            None => false,
        }
    })
}

/// The interface a frontend keeps while content with a drive is loaded.
/// Without playlists, the core sets no initial disk.
pub(super) static DISK_CONTROL: sys::retro_disk_control_ext_callback =
    sys::retro_disk_control_ext_callback {
        set_eject_state: Some(set_eject_state),
        get_eject_state: Some(get_eject_state),
        get_image_index: Some(get_image_index),
        set_image_index: Some(set_image_index),
        get_num_images: Some(get_num_images),
        replace_image_index: Some(replace_image_index),
        add_image_index: Some(add_image_index),
        set_initial_image: None,
        get_image_path: Some(get_image_path),
        get_image_label: Some(get_image_label),
    };

#[cfg(test)]
mod tests {
    use super::*;

    /// A retail NDD dump of type 0 for `region` (the system area's first
    /// word), or a development one for `None`.
    fn disk(region: Option<u32>) -> DiskImage {
        const BLOCK: usize = 232 * 85;
        let (record_bytes, lbas) = match region {
            Some(_) => (0xe8, [0, 1, 8, 9]),
            None => (0xc0, [2, 3, 10, 11]),
        };
        let mut record = vec![0u8; record_bytes];
        record[..4].copy_from_slice(&region.unwrap_or(0).to_be_bytes());
        record[4] = 0x10;
        record[5] = 0x10;
        record[0x18..0x1c].fill(0xff);
        record[0x1c] = 0x80;
        let mut bytes = vec![0; DISK_IMAGE_BYTES];
        for lba in lbas {
            for sector in bytes[lba * BLOCK..(lba + 1) * BLOCK].chunks_exact_mut(record_bytes) {
                sector.copy_from_slice(&record);
            }
        }
        DiskImage::new(bytes.into()).unwrap()
    }

    #[test]
    fn the_disks_region_names_its_ipl_file() {
        let mut ipl = vec![0; DISK_DRIVE_IPL_BYTES];
        ipl[..4].copy_from_slice(&DiskDriveIpl::SIGNATURE);
        let directory = std::env::temp_dir().join(format!("pinch64-dd-ipl-{}", std::process::id()));
        for (region, name) in [
            (Some(0xe848_d316), "64DD_IPL.bin"),
            (Some(0x2263_ee56), "64DD_IPL_US.bin"),
            (None, "64DD_IPL_DEV.bin"),
        ] {
            let disk = disk(region);
            let _ = std::fs::remove_dir_all(&directory);
            std::fs::create_dir_all(&directory).unwrap();
            // Only the other regions' files: refused, naming the file.
            for other in ["64DD_IPL.bin", "64DD_IPL_US.bin", "64DD_IPL_DEV.bin"] {
                if other != name {
                    std::fs::write(directory.join(other), &ipl).unwrap();
                }
            }
            let error = read_ipl(Some(&directory), &disk).err().unwrap();
            assert!(error.contains(name), "{error}");
            assert!(read_ipl(None, &disk).err().unwrap().contains(name));
            std::fs::write(directory.join(name), &ipl).unwrap();
            let (_, path) = read_ipl(Some(&directory), &disk).unwrap();
            assert_eq!(path, directory.join(name));
            // A file that is not an IPL is refused, naming it.
            std::fs::write(directory.join(name), [0; 16]).unwrap();
            let error = read_ipl(Some(&directory), &disk).err().unwrap();
            assert!(error.contains(name), "{error}");
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }
}
