// SPDX-License-Identifier: GPL-3.0-or-later

//! The 64DD: its IPL from the frontend's system directory, the disks a
//! frontend swaps through libretro's extended disk control interface, and
//! the files in the frontend's save directory that keep what games write to
//! them.
//!
//! Content is one disk image or an M3U playlist of them. The frontend lists
//! the disks by index and swaps one in by opening the tray, selecting an
//! index and closing it again. Opening the tray takes the disk out of the
//! drive between requests, as its eject button would. The list keeps the
//! unchanged image with what the guest wrote beside it, so closing the tray
//! on it again puts it back as the same disk, as the guest left it.
//!
//! A disk image is never written. What the guest writes to a disk named
//! `<name>.ndd` goes to `<name>.pinch64-disk` in the save directory, in the
//! format of [`DiskWrites::to_file`]: when the disk is ejected, within
//! [`SAVE_RUNS`] runs of a change while it is in the drive, and when the
//! content is unloaded. Each save replaces the [file](SaveFile) whole.
//! Loading the disk again puts the file's writes back before the console
//! runs. A file that holds writes to another disk, or that cannot be read,
//! is left as it is, and that disk's writes are not saved; neither are those
//! of a later list entry whose file an earlier entry already uses. The
//! player is told on screen.
//!
//! The callbacks run between entry points, on the frontend's thread, and
//! take the frontend lock like any entry point. They call no frontend
//! callback while holding it: warnings are logged after it is released.

use core::ffi::{CStr, c_char, c_uint};
use std::ffi::{CString, OsStr};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use pinch64_core::{
    DISK_DRIVE_IPL_BYTES, DISK_DUMP_MAX_BYTES, DISK_IMAGE_BYTES, DiskDriveIpl, DiskImage,
    DiskRegion, DiskWrites, MAME_DISK_IMAGE_BYTES,
};
use pinch64_host::CartridgeSession;

use super::save_file::{SaveFile, Warning};
use super::{Content, frontend, warn_text};
use crate::sys;

/// Content extensions of 64DD disk images.
const EXTENSIONS: [&[u8]; 2] = [b"ndd", b"d64"];

/// The extension of a disk's save file.
const SAVE_EXTENSION: &str = "pinch64-disk";

/// Runs between checks for new writes to the disk in the drive: about ten
/// seconds of NTSC fields.
pub(super) const SAVE_RUNS: u32 = 600;

/// The largest playlist the core reads.
const PLAYLIST_MAX_BYTES: usize = 1 << 16;

/// The largest save file the core reads: every block of a disk with its
/// LBA, and the header.
const SAVE_MAX_BYTES: usize = DISK_IMAGE_BYTES + (1 << 16);

fn extension(path: Option<&CStr>) -> Option<&[u8]> {
    path.and_then(|path| path.to_bytes().rsplit(|&byte| byte == b'.').next())
}

/// Whether content is an M3U playlist, by its path.
pub(super) fn is_playlist(path: Option<&CStr>) -> bool {
    extension(path).is_some_and(|extension| extension.eq_ignore_ascii_case(b"m3u"))
}

/// Whether content is a 64DD disk image or a playlist of them: its path
/// names one, or it has the size of an NDD or MAME dump. A D64 image has no
/// fixed size, so it needs its extension.
pub(super) fn is_disk(path: Option<&CStr>, bytes: &[u8]) -> bool {
    let named = extension(path).is_some_and(|extension| {
        EXTENSIONS
            .iter()
            .any(|disk| extension.eq_ignore_ascii_case(disk))
    });
    named || is_playlist(path) || [DISK_IMAGE_BYTES, MAME_DISK_IMAGE_BYTES].contains(&bytes.len())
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
        PathBuf::from(OsStr::from_bytes(path.to_bytes()))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(&*path.to_string_lossy())
    }
}

/// A host path as a frontend's path, or `None` if it holds a NUL.
fn frontend_path(path: &Path) -> Option<CString> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        CString::new(path.as_os_str().as_bytes()).ok()
    }
    #[cfg(not(unix))]
    {
        CString::new(path.to_string_lossy().into_owned()).ok()
    }
}

/// Read at most one byte more than `limit`, so an oversized file is refused
/// by the parser without reading all of it.
pub(super) fn read_bounded(path: &Path, limit: usize) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Where a disk's writes are saved, and what was saved there.
struct Save {
    /// `None` without a save directory or a disk name, or when the file
    /// there must be left as it is.
    file: Option<SaveFile>,
    saved: DiskWrites,
}

impl Save {
    /// The save for `image`, whose content file is named `stem`, in
    /// `directory`, holding what its file holds. The warning names a file
    /// that is left as it is.
    fn open(
        directory: Option<&Path>,
        stem: Option<&OsStr>,
        image: &DiskImage,
    ) -> (Self, Option<Warning>) {
        let (Some(directory), Some(stem)) = (directory, stem) else {
            return (Self::none(), None);
        };
        let mut name = stem.to_owned();
        name.push(".");
        name.push(SAVE_EXTENSION);
        let file = SaveFile::new(directory.join(name));
        let read = match read_bounded(file.target(), SAVE_MAX_BYTES) {
            Ok(bytes) => DiskWrites::from_file(image, &bytes).map_err(|error| error.to_string()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(DiskWrites::default()),
            Err(error) => Err(error.to_string()),
        };
        match read {
            Ok(saved) => (
                Self {
                    file: Some(file),
                    saved,
                },
                None,
            ),
            Err(reason) => (
                Self::none(),
                Some(Warning::unsaved(format!(
                    "Pinch64: {}: {reason}. The file is left as it is, and this disk's writes will not be saved.\n",
                    file.path().display()
                ))),
            ),
        }
    }

    fn none() -> Self {
        Self {
            file: None,
            saved: DiskWrites::default(),
        }
    }

    /// Save `writes` to `image` if they changed. The warning says why they
    /// were not saved, or not for certain.
    fn update(&mut self, image: &DiskImage, writes: &DiskWrites) -> Option<Warning> {
        let file = self.file.as_mut()?;
        if *writes == self.saved {
            return None;
        }
        let (saved, warning) = file.write("the disk", &writes.to_file(image));
        if saved {
            self.saved = writes.clone();
        }
        warning
    }
}

/// One disk the frontend listed.
pub(super) struct Disk {
    path: Option<CString>,
    label: CString,
    image: DiskImage,
    /// What the guest wrote to the disk, as of its last time out of the
    /// drive or as its save file held.
    writes: DiskWrites,
    save: Save,
}

impl Disk {
    /// A disk read from `bytes`, the content at `path`, labelled `label` or
    /// by its file name, with the writes its save file in `saves` holds. The
    /// warning names a save file that is left as it is.
    fn new(
        bytes: &[u8],
        path: Option<&CStr>,
        label: Option<&str>,
        saves: Option<&Path>,
    ) -> Result<(Self, Option<Warning>), String> {
        let image = DiskImage::from_dump(bytes).map_err(|error| format!("disk image: {error}"))?;
        let file = path.map(path_of);
        let stem = file.as_deref().and_then(Path::file_stem);
        let label = label
            .map(str::to_owned)
            .or_else(|| stem.map(|stem| stem.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "64DD disk".to_owned());
        let (save, warning) = Save::open(saves, stem, &image);
        Ok((
            Self {
                path: path.map(CStr::to_owned),
                label: CString::new(label).unwrap_or_default(),
                writes: save.saved.clone(),
                image,
                save,
            },
            warning,
        ))
    }

    /// The disk in the file at `path`.
    fn read(
        path: &Path,
        label: Option<&str>,
        saves: Option<&Path>,
    ) -> Result<(Self, Option<Warning>), String> {
        let name =
            frontend_path(path).ok_or_else(|| format!("{}: a NUL in the path", path.display()))?;
        let bytes = read_bounded(path, DISK_DUMP_MAX_BYTES)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        Self::new(&bytes, Some(&name), label, saves)
            .map_err(|error| format!("{}: {error}", path.display()))
    }

    pub(super) fn image(&self) -> &DiskImage {
        &self.image
    }

    /// What the guest wrote to the disk, which goes into the drive with it.
    pub(super) fn writes(&self) -> &DiskWrites {
        &self.writes
    }

    pub(super) fn label(&self) -> std::borrow::Cow<'_, str> {
        self.label.to_string_lossy()
    }

    /// Save the writes the disk took out of the drive, if they changed.
    fn save(&mut self) -> Option<Warning> {
        self.save.update(&self.image, &self.writes)
    }

    /// Stop saving the disk, numbered `number` in the list, if one of
    /// `others` keeps its writes in the same file: two entries saving to one
    /// file would replace each other's progress.
    fn share_file<'a>(
        &mut self,
        number: usize,
        mut others: impl Iterator<Item = (usize, &'a Disk)>,
    ) -> Option<Warning> {
        let file = self.save.file.as_ref()?;
        let (other, _) = others.find(|(_, other)| {
            let other = other.save.file.as_ref();
            other.is_some_and(|other| other.is_also(file))
        })?;
        let warning = format!(
            "Pinch64: {} already keeps the writes of disk {} in the list, so those of disk {number} ({}) will not be saved\n",
            file.path().display(),
            other + 1,
            self.label(),
        );
        self.save = Save::none();
        Some(Warning::unsaved(warning))
    }
}

/// Log `warning` about a disk's writes, and tell the player on screen. Call
/// it without the frontend lock.
pub(super) fn report(warning: &Warning) {
    warning.report(
        c"64DD disk progress\nis not being saved.",
        c"64DD disk progress\nmay not survive a power cut.",
    );
}

/// The disks a playlist at `path` names: one file per line, relative to the
/// playlist's directory, each with an optional `|label`. Blank lines and
/// lines starting with `#` are skipped.
fn playlist(bytes: &[u8], path: &Path) -> Result<Vec<(PathBuf, Option<String>)>, String> {
    if bytes.len() > PLAYLIST_MAX_BYTES {
        return Err(format!("{}: too large for a playlist", path.display()));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| format!("{}: a playlist must be UTF-8 text", path.display()))?;
    let directory = path.parent().unwrap_or(Path::new(""));
    let entries: Vec<_> = text
        .lines()
        .map(|line| line.trim_start_matches('\u{feff}').trim())
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (file, label) = match line.split_once('|') {
                Some((file, label)) => (file.trim(), Some(label.trim())),
                None => (line, None),
            };
            let label = label.filter(|label| !label.is_empty()).map(str::to_owned);
            (directory.join(file), label)
        })
        .collect();
    if entries.is_empty() {
        return Err(format!("{}: the playlist names no disk", path.display()));
    }
    Ok(entries)
}

/// The disk the frontend asked to start with through `set_initial_image`,
/// by index and path, until the next load takes it.
static INITIAL: Mutex<Option<(usize, CString)>> = Mutex::new(None);

/// The disks of content, and the one to insert first.
pub(super) struct Media {
    disks: Vec<Disk>,
    first: usize,
    /// Save files left as they are, for the player.
    pub(super) warnings: Vec<Warning>,
}

impl Media {
    /// Read content at `path`: a disk image, or a playlist of them. The
    /// frontend's initial disk is inserted first when its index and path
    /// match the list.
    pub(super) fn read(
        bytes: &[u8],
        path: Option<&CStr>,
        saves: Option<&Path>,
    ) -> Result<Self, String> {
        let initial = INITIAL
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let mut warnings = Vec::new();
        let disks = if is_playlist(path) {
            let file = path_of(path.ok_or("a playlist needs its path")?);
            let mut disks: Vec<Disk> = Vec::new();
            for (entry, label) in playlist(bytes, &file)? {
                let (mut disk, warning) = Disk::read(&entry, label.as_deref(), saves)?;
                warnings.extend(warning);
                let shared = disk.share_file(disks.len() + 1, disks.iter().enumerate());
                warnings.extend(shared);
                disks.push(disk);
            }
            disks
        } else {
            let (disk, warning) = Disk::new(bytes, path, None, saves)?;
            warnings.extend(warning);
            vec![disk]
        };
        let first = initial
            .filter(|(index, path)| {
                disks
                    .get(*index)
                    .is_some_and(|disk| disk.path.as_ref() == Some(path))
            })
            .map_or(0, |(index, _)| index);
        Ok(Self {
            disks,
            first,
            warnings,
        })
    }

    /// The disk to insert first.
    pub(super) fn first(&self) -> &Disk {
        &self.disks[self.first]
    }

    /// The disk that names the content: the list's first, whichever disk
    /// goes in first.
    pub(super) fn names(&self) -> &Disk {
        &self.disks[0]
    }
}

/// The frontend's disk list and the tray.
pub(super) struct Disks {
    /// `None` for an index added but not yet given a disk.
    disks: Vec<Option<Disk>>,
    /// The selected disk; `disks.len()` or more for none.
    index: usize,
    ejected: bool,
    /// Runs since the last check for new writes.
    runs: u32,
    /// Where disks added later keep their writes.
    saves: Option<PathBuf>,
}

impl Disks {
    /// The list of `media`, with its first disk in the drive.
    pub(super) fn new(media: Media, saves: Option<PathBuf>) -> Self {
        Self {
            index: media.first,
            disks: media.disks.into_iter().map(Some).collect(),
            ejected: false,
            runs: 0,
            saves,
        }
    }

    fn selected(&self) -> Option<&Disk> {
        self.disks.get(self.index).and_then(Option::as_ref)
    }

    /// Save new writes to the disk in the drive. The warning says why they
    /// were not saved, or not for certain.
    fn save_inserted(&mut self, session: &CartridgeSession) -> Option<Warning> {
        if self.ejected {
            return None;
        }
        let writes = session.machine().disk_writes()?;
        let disk = self.disks.get_mut(self.index)?.as_mut()?;
        disk.save.update(&disk.image, writes)
    }

    /// Save new writes to every listed disk, as the content closes: a save
    /// that failed at eject is tried again.
    pub(super) fn save(&mut self, session: &CartridgeSession) -> Option<Warning> {
        let inserted = (!self.ejected).then_some(self.index);
        let listed = self
            .disks
            .iter_mut()
            .enumerate()
            .filter(|&(index, _)| Some(index) != inserted)
            .filter_map(|(_, disk)| disk.as_mut()?.save())
            .reduce(Warning::and);
        listed
            .into_iter()
            .chain(self.save_inserted(session))
            .reduce(Warning::and)
    }

    /// Count a run, and save new writes to the disk in the drive every
    /// [`SAVE_RUNS`] runs.
    pub(super) fn after_run(&mut self, session: &CartridgeSession) -> Option<Warning> {
        self.runs += 1;
        if self.runs < SAVE_RUNS {
            return None;
        }
        self.runs = 0;
        self.save_inserted(session)
    }

    /// The most a listed disk's writes add to a state: room a state needs
    /// beyond the disk inserted at load, should another disk go in.
    pub(super) fn largest_writes(&self) -> usize {
        self.disks
            .iter()
            .flatten()
            .map(|disk| disk.writes.to_file(&disk.image).len())
            .max()
            .unwrap_or(0)
    }
}

/// Run `action` on the loaded content's disks and session, or return
/// `otherwise` without a drive. The warning it returns is logged once the
/// frontend lock is released.
fn with_disks<T>(
    otherwise: T,
    action: impl FnOnce(&mut Disks, &mut CartridgeSession) -> (T, Option<Warning>),
) -> T {
    let (result, warning) = {
        let mut state = frontend();
        match state.content.as_mut() {
            Some(Content::Cartridge(cartridge)) => match cartridge.disks.as_mut() {
                Some(disks) => action(disks, &mut cartridge.session),
                None => (otherwise, None),
            },
            _ => (otherwise, None),
        }
    };
    if let Some(warning) = warning {
        report(&warning);
    }
    result
}

unsafe extern "C" fn set_eject_state(ejected: bool) -> bool {
    with_disks(false, |disks, session| {
        if disks.ejected == ejected {
            return (true, None);
        }
        let mut warning = None;
        if ejected {
            if let Some(disk) = disks.disks.get_mut(disks.index).and_then(Option::as_mut) {
                // `None` after a halt: the disk stays in.
                let Some((image, writes)) = session.take_disk() else {
                    return (false, None);
                };
                disk.image = image;
                disk.writes = writes;
                warning = disk.save.update(&disk.image, &disk.writes);
            }
        } else if let Some(disk) = disks.selected()
            && !session.insert_disk_with_writes(disk.image.clone(), disk.writes.clone())
        {
            return (false, None);
        }
        disks.ejected = ejected;
        disks.runs = 0;
        (true, warning)
    })
}

unsafe extern "C" fn get_eject_state() -> bool {
    with_disks(false, |disks, _| (disks.ejected, None))
}

unsafe extern "C" fn get_image_index() -> c_uint {
    with_disks(0, |disks, _| {
        let index = disks.index.min(disks.disks.len());
        (c_uint::try_from(index).unwrap_or(c_uint::MAX), None)
    })
}

unsafe extern "C" fn set_image_index(index: c_uint) -> bool {
    with_disks(false, |disks, _| {
        let index = index as usize;
        // An added index cannot be used until it has a disk.
        if !disks.ejected || disks.disks.get(index).is_some_and(Option::is_none) {
            return (false, None);
        }
        disks.index = index.min(disks.disks.len());
        (true, None)
    })
}

unsafe extern "C" fn get_num_images() -> c_uint {
    with_disks(0, |disks, _| {
        let count = disks.disks.len();
        (c_uint::try_from(count).unwrap_or(c_uint::MAX), None)
    })
}

/// A disk from `info`, as `retro_load_game` content: its bytes when the
/// frontend passes them, else the file at its path.
///
/// # Safety
///
/// `info`'s `data` is null or readable for `size` bytes, and its `path` is
/// null or NUL-terminated.
unsafe fn disk_from(
    info: &sys::retro_game_info,
    saves: Option<&Path>,
) -> Result<(Disk, Option<Warning>), String> {
    // SAFETY: as the caller promises.
    let path = (!info.path.is_null()).then(|| unsafe { CStr::from_ptr(info.path) });
    if !info.data.is_null() {
        // SAFETY: as the caller promises.
        let bytes = unsafe { core::slice::from_raw_parts(info.data.cast::<u8>(), info.size) };
        return Disk::new(bytes, path, None, saves);
    }
    let path = path.ok_or("the frontend named no disk image")?;
    Disk::read(&path_of(path), None, saves)
}

unsafe extern "C" fn replace_image_index(index: c_uint, info: *const sys::retro_game_info) -> bool {
    let index = index as usize;
    let Some(saves) = with_disks(None, |disks, _| (Some(disks.saves.clone()), None)) else {
        return false;
    };
    // SAFETY: libretro gives `info` the requirements of `retro_load_game`'s.
    let replacement = match unsafe { info.as_ref() } {
        // SAFETY: as above.
        Some(info) => match unsafe { disk_from(info, saves.as_deref()) } {
            Ok((disk, warning)) => {
                if let Some(warning) = warning {
                    report(&warning);
                }
                Some(disk)
            }
            Err(error) => {
                warn_text(&format!("Pinch64: the disk was not added: {error}\n"));
                return false;
            }
        },
        None => None,
    };
    with_disks(false, |disks, _| {
        if !disks.ejected || index >= disks.disks.len() {
            return (false, None);
        }
        // The entry's progress is saved before it goes.
        let mut warning = disks.disks[index].as_mut().and_then(Disk::save);
        match replacement {
            Some(mut disk) => {
                let others = disks
                    .disks
                    .iter()
                    .enumerate()
                    .filter(|&(other, _)| other != index);
                let others = others.filter_map(|(other, disk)| Some((other, disk.as_ref()?)));
                warning = warning
                    .into_iter()
                    .chain(disk.share_file(index + 1, others))
                    .reduce(Warning::and);
                disks.disks[index] = Some(disk);
            }
            None => {
                disks.disks.remove(index);
                if disks.index == index {
                    disks.index = disks.disks.len();
                } else if disks.index > index {
                    disks.index -= 1;
                }
            }
        }
        (true, warning)
    })
}

unsafe extern "C" fn add_image_index() -> bool {
    with_disks(false, |disks, _| {
        // An index past the list means no disk, and stays so.
        if disks.index >= disks.disks.len() {
            disks.index += 1;
        }
        disks.disks.push(None);
        (true, None)
    })
}

unsafe extern "C" fn set_initial_image(index: c_uint, path: *const c_char) -> bool {
    if path.is_null() {
        return false;
    }
    // SAFETY: the frontend passes a NUL-terminated path, read during the call.
    let path = unsafe { CStr::from_ptr(path) }.to_owned();
    *INITIAL.lock().unwrap_or_else(PoisonError::into_inner) = Some((index as usize, path));
    true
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
        let copied = match disks.disks.get(index as usize).and_then(Option::as_ref) {
            // SAFETY: the frontend passes `s` writable for `len` bytes.
            Some(Disk {
                path: Some(path), ..
            }) => unsafe { copy_out(path, s, len) },
            _ => false,
        };
        (copied, None)
    })
}

unsafe extern "C" fn get_image_label(index: c_uint, s: *mut c_char, len: usize) -> bool {
    with_disks(false, |disks, _| {
        let copied = match disks.disks.get(index as usize).and_then(Option::as_ref) {
            // SAFETY: the frontend passes `s` writable for `len` bytes.
            Some(disk) => unsafe { copy_out(&disk.label, s, len) },
            None => false,
        };
        (copied, None)
    })
}

/// The interface a frontend keeps. The core offers it before content is
/// loaded, so the frontend can choose a playlist's first disk, and withdraws
/// it when loaded content has no drive.
pub(super) static DISK_CONTROL: sys::retro_disk_control_ext_callback =
    sys::retro_disk_control_ext_callback {
        set_eject_state: Some(set_eject_state),
        get_eject_state: Some(get_eject_state),
        get_image_index: Some(get_image_index),
        set_image_index: Some(set_image_index),
        get_num_images: Some(get_num_images),
        replace_image_index: Some(replace_image_index),
        add_image_index: Some(add_image_index),
        set_initial_image: Some(set_initial_image),
        get_image_path: Some(get_image_path),
        get_image_label: Some(get_image_label),
    };

#[cfg(test)]
mod tests {
    use super::super::save_file::Kind;
    use super::*;

    /// A retail NDD dump of type 0 for `region` (the system area's first
    /// word), or a development one for `None`.
    fn disk(region: Option<u32>) -> DiskImage {
        DiskImage::new(disk_bytes(region).into()).unwrap()
    }

    /// The bytes of [`disk`]`(region)`.
    fn disk_bytes(region: Option<u32>) -> Vec<u8> {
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
        bytes
    }

    /// Writes of `fill` to one block of a type 0 disk, built as the file
    /// format lays them out.
    fn one_block(image: &DiskImage, fill: u8) -> DiskWrites {
        let mut file = DiskWrites::default().to_file(image);
        file[40..44].copy_from_slice(&1u32.to_be_bytes());
        file.extend(30u16.to_be_bytes());
        file.extend([fill; 232 * 85]);
        DiskWrites::from_file(image, &file).unwrap()
    }

    fn scratch(name: &str) -> PathBuf {
        let directory =
            std::env::temp_dir().join(format!("pinch64-dd-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn the_disks_region_names_its_ipl_file() {
        let mut ipl = vec![0; DISK_DRIVE_IPL_BYTES];
        ipl[..4].copy_from_slice(&DiskDriveIpl::SIGNATURE);
        for (region, name) in [
            (Some(0xe848_d316), "64DD_IPL.bin"),
            (Some(0x2263_ee56), "64DD_IPL_US.bin"),
            (None, "64DD_IPL_DEV.bin"),
        ] {
            let disk = disk(region);
            let directory = scratch("ipl");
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
            std::fs::remove_dir_all(&directory).unwrap();
        }
    }

    #[test]
    fn a_playlist_names_disks_beside_it_with_optional_labels() {
        let path = Path::new("/games/Doshin/Doshin.m3u");
        let text = "\u{feff}# disks\r\nDoshin.ndd\r\n\r\n  sub/Kyojin.ndd | Expansion  \r\n/abs/Third.d64|\r\n";
        assert_eq!(
            playlist(text.as_bytes(), path).unwrap(),
            [
                (PathBuf::from("/games/Doshin/Doshin.ndd"), None),
                (
                    PathBuf::from("/games/Doshin/sub/Kyojin.ndd"),
                    Some("Expansion".to_owned())
                ),
                (PathBuf::from("/abs/Third.d64"), None),
            ]
        );
        assert!(playlist(b"# nothing\n\n", path).is_err());
        assert!(playlist(&[0xff, 0xfe], path).is_err());
        assert!(playlist(&vec![b'a'; PLAYLIST_MAX_BYTES + 1], path).is_err());
    }

    #[test]
    fn list_entries_never_share_a_save_file() {
        let directory = scratch("shared");
        let saves = directory.join("saves");
        std::fs::create_dir_all(directory.join("sub")).unwrap();
        std::fs::write(directory.join("Game.ndd"), disk_bytes(Some(0xe848_d316))).unwrap();
        std::fs::write(directory.join("sub/Game.ndd"), disk_bytes(None)).unwrap();
        std::fs::write(directory.join("Other.ndd"), disk_bytes(None)).unwrap();
        let playlist = directory.join("Set.m3u");
        // The same disk twice, and another disk whose name is the same.
        for (text, shared) in [
            ("Game.ndd\nOther.ndd\nGame.ndd\n", 2),
            ("Game.ndd\nOther.ndd\nsub/Game.ndd\n", 2),
        ] {
            let path = frontend_path(&playlist).unwrap();
            let media = Media::read(text.as_bytes(), Some(&path), Some(&saves)).unwrap();
            let files: Vec<_> = media
                .disks
                .iter()
                .map(|disk| disk.save.file.as_ref().map(|file| file.path().to_owned()))
                .collect();
            assert_eq!(files[0], Some(saves.join("Game.pinch64-disk")));
            assert_eq!(files[1], Some(saves.join("Other.pinch64-disk")));
            assert_eq!(files[shared], None, "{text}");
            assert_eq!(media.warnings.len(), 1);
            assert!(media.warnings[0].text.contains("disk 1"));
            assert!(media.warnings[0].text.contains("disk 3"));
        }
        // A copy of the disk whose save is a link to the first one's.
        #[cfg(unix)]
        {
            let game = disk_bytes(Some(0xe848_d316));
            std::fs::write(directory.join("Copy.ndd"), &game).unwrap();
            std::fs::create_dir_all(&saves).unwrap();
            let image = DiskImage::from_dump(&game).unwrap();
            let writes = DiskWrites::default().to_file(&image);
            std::fs::write(saves.join("Game.pinch64-disk"), writes).unwrap();
            std::os::unix::fs::symlink("Game.pinch64-disk", saves.join("Copy.pinch64-disk"))
                .unwrap();
            let path = frontend_path(&playlist).unwrap();
            let media = Media::read(b"Game.ndd\nCopy.ndd\n", Some(&path), Some(&saves)).unwrap();
            assert!(media.disks[0].save.file.is_some() && media.disks[1].save.file.is_none());
            assert_eq!(media.warnings.len(), 1);

            // If the first save doesn't exist yet, each disk gets its own.
            std::fs::remove_file(saves.join("Game.pinch64-disk")).unwrap();
            let mut media =
                Media::read(b"Game.ndd\nCopy.ndd\n", Some(&path), Some(&saves)).unwrap();
            assert!(media.warnings.is_empty());
            for (disk, fill) in media.disks.iter_mut().zip([1, 2]) {
                disk.writes = one_block(&image, fill);
                assert_eq!(disk.save(), None);
            }
            for (name, fill) in [("Game", 1), ("Copy", 2)] {
                let bytes = std::fs::read(saves.join(format!("{name}.pinch64-disk"))).unwrap();
                assert_eq!(bytes, one_block(&image, fill).to_file(&image), "{name}");
            }

            // A disk that is added once the first one's save exists, also in
            // a save directory that is a link.
            let linked = directory.join("linked");
            std::os::unix::fs::symlink(&saves, &linked).unwrap();
            for saves in [&saves, &linked] {
                for name in ["Game", "Copy"] {
                    let _ = std::fs::remove_file(saves.join(format!("{name}.pinch64-disk")));
                }
                let open =
                    |name: &str| Disk::read(&directory.join(name), None, Some(saves)).unwrap();
                let (mut first, _) = open("Game.ndd");
                first.writes = one_block(&image, 1);
                assert_eq!(first.save(), None);
                std::os::unix::fs::symlink("Game.pinch64-disk", saves.join("Copy.pinch64-disk"))
                    .unwrap();
                let (mut added, _) = open("Copy.ndd");
                assert!(added.share_file(2, [(0, &first)].into_iter()).is_some());
                assert!(added.save.file.is_none());
            }
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn a_save_file_keeps_its_disks_writes_and_no_other_disks() {
        let directory = scratch("save");
        let image = disk(Some(0xe848_d316));
        let stem = OsStr::new("Game");
        let file = directory.join("Game.pinch64-disk");
        // No file yet: nothing saved, and nothing written until a change.
        let (mut save, warning) = Save::open(Some(&directory), Some(stem), &image);
        assert!(warning.is_none() && save.saved.is_empty());
        assert_eq!(save.update(&image, &DiskWrites::default()), None);
        assert!(!file.exists());
        let written = one_block(&image, 0x5a);
        assert_eq!(save.update(&image, &written), None);
        assert_eq!(std::fs::read(&file).unwrap(), written.to_file(&image));
        // Where a save can't be confirmed, it counts as saved all the same,
        // so it isn't written again for as long as nothing changes.
        save.file = save.file.take().map(SaveFile::without_flush);
        let next = one_block(&image, 0x5b);
        assert_eq!(save.update(&image, &next).unwrap().kind, Kind::Unconfirmed);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(save.update(&image, &next), None);
        assert!(!file.exists());
        assert_eq!(save.update(&image, &written), None);
        let (reopened, warning) = Save::open(Some(&directory), Some(stem), &image);
        assert!(warning.is_none());
        assert_eq!(reopened.saved, written);

        // Another disk's file is left as it is, and nothing is saved over it.
        let other = disk(None);
        let (mut refused, warning) = Save::open(Some(&directory), Some(stem), &other);
        let warning = warning.unwrap().text;
        assert!(warning.contains("another disk") && warning.contains("Game.pinch64-disk"));
        assert!(refused.saved.is_empty());
        assert_eq!(refused.update(&other, &one_block(&other, 1)), None);
        assert_eq!(std::fs::read(&file).unwrap(), written.to_file(&image));
        // So is a file that is not a writes file.
        std::fs::write(directory.join("Junk.pinch64-disk"), b"junk").unwrap();
        let (junk, warning) = Save::open(Some(&directory), Some(OsStr::new("Junk")), &image);
        assert!(junk.file.is_none() && warning.is_some());
        // Without a directory or a name, nothing is saved.
        assert!(Save::open(None, Some(stem), &image).0.file.is_none());
        assert!(Save::open(Some(&directory), None, &image).0.file.is_none());
        std::fs::remove_dir_all(&directory).unwrap();
    }
}
