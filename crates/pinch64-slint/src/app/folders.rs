// SPDX-License-Identifier: GPL-3.0-or-later

//! Choose the games folder with a gamepad, which can't work the system's
//! folder window. Folders are read on threads that nothing joins, because a
//! dead network drive can hold one for minutes.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use pinch64_player::library::is_candidate;
use slint::{ComponentHandle, ModelRc, SharedString, StandardListViewItem, VecModel};

use super::Desktop;
use crate::{AppWindow, FolderAction, FolderStatus, FolderView, PlayerMessages};

/// Reads that may be under way at once. One that was left can hang.
const READERS: usize = 4;
/// How long the links in a folder may take together.
const LINKS: Duration = Duration::from_millis(500);

#[derive(Clone, Debug, PartialEq, Eq)]
enum Name {
    Home,
    Computer,
    /// The name of a folder, or the whole path of a drive.
    Own(String),
}

type Row = (Name, PathBuf);

#[derive(Debug, Default, PartialEq, Eq)]
struct Listing {
    rows: Vec<Row>,
    /// The files here that may be games.
    games: usize,
}

type Slot = Arc<Mutex<Option<io::Result<Listing>>>>;

pub(super) struct Folders {
    wake: Arc<dyn Fn() + Send + Sync>,
    /// The folder on show, or none for the places to start from.
    at: Option<PathBuf>,
    /// The folder to select once its row is there.
    from: Option<PathBuf>,
    rows: Vec<Row>,
    slot: Option<Slot>,
    readers: Vec<Weak<Mutex<Option<io::Result<Listing>>>>>,
    revision: u64,
    view: FolderView,
}

impl Folders {
    pub(super) fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            wake: Arc::new(wake),
            at: None,
            from: None,
            rows: Vec::new(),
            slot: None,
            readers: Vec::new(),
            revision: 0,
            view: FolderView::default(),
        }
    }

    pub(super) fn showing(&self) -> bool {
        self.view.showing
    }

    /// Start in the folder in use, or where the drives are listed.
    pub(super) fn show(&mut self, folder: Option<PathBuf>) {
        self.view.showing = true;
        self.go(folder, None);
    }

    pub(super) fn close(&mut self) {
        self.view = FolderView::default();
        self.slot = None;
        self.rows = Vec::new();
    }

    fn go(&mut self, at: Option<PathBuf>, from: Option<PathBuf>) {
        self.view.folder = match &at {
            Some(folder) => folder.to_string_lossy().as_ref().into(),
            None => SharedString::default(),
        };
        (self.at, self.from) = (at, from);
        self.rows.clear();
        self.view.games = 0;
        self.view.selected = -1;
        self.view.status = FolderStatus::Reading;
        self.renew();
        self.slot = None;
        self.readers.retain(|slot| slot.strong_count() > 0);
        let slot = Slot::default();
        let (at, answer, wake) = (self.at.clone(), slot.clone(), self.wake.clone());
        // The places don't touch the drives, so they are always there to go to.
        let counted = self.at.is_some();
        if counted && self.readers.len() >= READERS {
            self.view.status = FolderStatus::Busy;
            return;
        }
        let started = std::thread::Builder::new()
            .name("folder list".into())
            .spawn(move || {
                let listing = match at {
                    Some(folder) => read(&folder, &answer),
                    None => Ok(Listing {
                        rows: places(),
                        games: 0,
                    }),
                };
                *answer.lock().unwrap_or_else(PoisonError::into_inner) = Some(listing);
                drop(answer);
                wake();
            })
            .is_ok();
        if started {
            if counted {
                self.readers.push(Arc::downgrade(&slot));
            }
            self.slot = Some(slot);
        } else {
            self.view.status = FolderStatus::Unreadable;
        }
    }

    fn renew(&mut self) {
        self.revision += 1;
        self.view.key = self.revision.to_string().into();
    }

    fn up(&mut self) {
        if let Some(folder) = self.at.take() {
            self.go(folder.parent().map(Path::to_owned), Some(folder));
        }
    }

    fn enter(&mut self, row: usize) {
        if let Some((_, folder)) = self.rows.get(row) {
            self.go(Some(folder.clone()), None);
        }
    }

    /// The folder on show, once it could be read.
    fn chosen(&self) -> Option<PathBuf> {
        self.at
            .clone()
            .filter(|_| self.view.status == FolderStatus::Ready)
    }

    fn observe(&mut self) {
        let listing = self
            .slot
            .as_ref()
            .and_then(|slot| slot.lock().unwrap_or_else(PoisonError::into_inner).take());
        let Some(listing) = listing else { return };
        self.slot = None;
        match listing {
            Ok(listing) => {
                self.rows = listing.rows;
                self.view.games = i32::try_from(listing.games).unwrap_or(i32::MAX);
                self.view.status = FolderStatus::Ready;
            }
            Err(_) => self.view.status = FolderStatus::Unreadable,
        }
        let from = self
            .from
            .take()
            .and_then(|from| self.rows.iter().position(|(_, folder)| *folder == from));
        self.view.selected = match from {
            Some(row) => row as i32,
            None if self.rows.is_empty() => -1,
            None => 0,
        };
        self.renew();
    }

    /// True when the page or its rows changed.
    pub(super) fn project(&mut self, ui: &AppWindow) -> bool {
        self.observe();
        if ui.get_folders() == self.view {
            return false;
        }
        let text = ui.global::<PlayerMessages>();
        let rows = self
            .rows
            .iter()
            .map(|(name, _)| {
                StandardListViewItem::from(match name {
                    Name::Home => text.get_home_folder(),
                    Name::Computer => text.get_whole_computer(),
                    Name::Own(name) => name.into(),
                })
            })
            .collect::<Vec<_>>();
        ui.set_folder_rows(ModelRc::new(VecModel::from(rows)));
        ui.set_folders(self.view.clone());
        true
    }
}

/// Nothing here touches what is in the folder, except where a link leads.
fn read(folder: &Path, slot: &Slot) -> io::Result<Listing> {
    let mut listing = Listing::default();
    let mut links = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || hidden(&entry) {
            continue;
        }
        if kind.is_symlink() {
            links.push((name, path));
        } else if kind.is_dir() {
            listing.rows.push((Name::Own(name), path));
        } else {
            listing.games += usize::from(is_candidate(&path));
        }
    }
    follow(links, slot, &mut listing);
    listing.rows.sort_by_cached_key(|(name, path)| {
        let Name::Own(name) = name else {
            unreachable!("a folder has a name of its own")
        };
        (name.to_lowercase(), path.clone())
    });
    Ok(listing)
}

/// Add what the links lead to. One to a dead drive must not hide the rest of
/// the folder, so this leaves out those that take too long.
fn follow(links: Vec<(String, PathBuf)>, slot: &Slot, listing: &mut Listing) {
    if links.is_empty() {
        return;
    }
    let deadline = Instant::now() + LINKS;
    let (found, targets) = std::sync::mpsc::channel();
    // It counts as a reader while it hangs.
    let reader = slot.clone();
    let started = std::thread::Builder::new()
        .name("folder links".into())
        .spawn(move || {
            for (name, path) in links {
                if let Ok(target) = std::fs::metadata(&path)
                    && found.send((name, path, target.is_dir())).is_err()
                {
                    break;
                }
            }
            drop(reader);
        });
    if started.is_err() {
        return;
    }
    while let Ok((name, path, folder)) =
        targets.recv_timeout(deadline.saturating_duration_since(Instant::now()))
    {
        if folder {
            listing.rows.push((Name::Own(name), path));
        } else {
            listing.games += usize::from(is_candidate(&path));
        }
    }
}

/// Of a link too, not of what it leads to.
#[cfg(windows)]
fn hidden(entry: &std::fs::DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN;
    entry
        .metadata()
        .is_ok_and(|entry| entry.file_attributes() & FILE_ATTRIBUTE_HIDDEN.0 != 0)
}

#[cfg(not(windows))]
fn hidden(_: &std::fs::DirEntry) -> bool {
    false
}

/// Where to start: the player's own folder, then the drives. Listing them
/// touches none, so a dead one can't hold it up.
fn places() -> Vec<Row> {
    let home = std::env::home_dir().filter(|home| home.is_absolute());
    let drives = drives()
        .into_iter()
        .map(|drive| (Name::Own(drive.to_string_lossy().into_owned()), drive));
    let mut places: Vec<_> = home.map(|home| (Name::Home, home)).into_iter().collect();
    places.extend(drives);
    if cfg!(not(windows)) {
        places.push((Name::Computer, PathBuf::from("/")));
    }
    places
}

#[cfg(windows)]
fn drives() -> Vec<PathBuf> {
    // SAFETY: The call takes nothing and returns one bit for each letter.
    let present = unsafe { windows::Win32::Storage::FileSystem::GetLogicalDrives() };
    (b'A'..=b'Z')
        .enumerate()
        .filter(|(bit, _)| present >> bit & 1 != 0)
        .map(|(_, letter)| PathBuf::from(format!("{}:\\", char::from(letter))))
        .collect()
}

#[cfg(target_os = "linux")]
fn drives() -> Vec<PathBuf> {
    std::fs::read("/proc/self/mounts")
        .map(|mounts| removable(&mounts))
        .unwrap_or_default()
}

#[cfg(not(any(windows, target_os = "linux")))]
fn drives() -> Vec<PathBuf> {
    read(Path::new("/Volumes"), &Slot::default())
        .map(|volumes| volumes.rows.into_iter().map(|(_, path)| path).collect())
        .unwrap_or_default()
}

/// The mounts in the places for drives and memory cards.
#[cfg(target_os = "linux")]
fn removable(mounts: &[u8]) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let mut drives: Vec<_> = mounts
        .split(|&byte| byte == b'\n')
        .filter_map(|line| line.split(|&byte| byte == b' ').nth(1))
        .filter(|path| {
            [&b"/run/media/"[..], b"/media/", b"/mnt/"]
                .iter()
                .any(|place| path.starts_with(place))
        })
        .map(|path| PathBuf::from(std::ffi::OsString::from_vec(unescape(path))))
        .collect();
    drives.sort();
    drives.dedup();
    drives
}

/// The kernel writes a space, tab, newline or backslash as three octal digits.
#[cfg(target_os = "linux")]
fn unescape(mut path: &[u8]) -> Vec<u8> {
    let mut plain = Vec::with_capacity(path.len());
    while let Some((&byte, rest)) = path.split_first() {
        path = rest;
        if byte == b'\\'
            && let [a @ b'0'..=b'3', b @ b'0'..=b'7', c @ b'0'..=b'7', rest @ ..] = rest
        {
            plain.push((a - b'0') << 6 | (b - b'0') << 3 | (c - b'0'));
            path = rest;
        } else {
            plain.push(byte);
        }
    }
    plain
}

impl Desktop {
    pub(super) fn folder_action(
        &mut self,
        ui: &AppWindow,
        action: FolderAction,
        row: i32,
        key: &str,
    ) {
        if self.closing || self.picking || !self.folders.showing() || self.folders.view.key != key {
            return;
        }
        match action {
            FolderAction::Back => self.folders.close(),
            FolderAction::Up => self.folders.up(),
            FolderAction::Places => self.folders.go(None, None),
            FolderAction::Enter => {
                if let Ok(row) = usize::try_from(row) {
                    self.folders.enter(row);
                }
            }
            FolderAction::Use => {
                if let Some(folder) = self.folders.chosen() {
                    self.folders.close();
                    self.library.choose(&self.profile, folder);
                }
            }
        }
        self.observe(ui, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_lists_its_folders_in_order_and_counts_the_games() {
        let directory = tempfile::tempdir().unwrap();
        let at = |name: &str| directory.path().join(name);
        for name in ["beta", "Alpha", ".hidden", "folder.z64"] {
            std::fs::create_dir(at(name)).unwrap();
        }
        for name in ["one.z64", "two.ZIP", "notes.txt"] {
            std::fs::write(at(name), b"").unwrap();
        }
        let listing = read(directory.path(), &Slot::default()).unwrap();
        let rows = ["Alpha", "beta", "folder.z64"].map(|name| (Name::Own(name.into()), at(name)));
        assert_eq!(listing.rows, rows);
        assert_eq!(listing.games, 2);
        assert!(read(&at("missing"), &Slot::default()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_folder_is_one_and_a_broken_link_is_left_out() {
        use std::os::unix::fs::symlink;
        let directory = tempfile::tempdir().unwrap();
        let at = |name: &str| directory.path().join(name);
        std::fs::create_dir(at("real")).unwrap();
        symlink(at("real"), at("link")).unwrap();
        symlink(at("gone"), at("broken")).unwrap();
        let rows = ["link", "real"].map(|name| (Name::Own(name.into()), at(name)));
        assert_eq!(read(directory.path(), &Slot::default()).unwrap().rows, rows);
    }

    #[test]
    fn dead_drives_leave_a_way_to_the_starting_places() {
        let directory = tempfile::tempdir().unwrap();
        let mut folders = Folders::new(|| {});
        let mut held: Vec<_> = (0..READERS).map(|_| Slot::default()).collect();
        folders.readers = held.iter().map(Arc::downgrade).collect();
        let settled = |folders: &mut Folders| {
            for _ in 0..2000 {
                folders.observe();
                if folders.view.status != FolderStatus::Reading {
                    return folders.view.status;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("the folder was never read");
        };
        folders.show(Some(directory.path().to_owned()));
        assert_eq!(folders.view.status, FolderStatus::Busy);
        assert_eq!(folders.chosen(), None);
        folders.go(None, None);
        assert_eq!(settled(&mut folders), FolderStatus::Ready);
        assert!(!folders.rows.is_empty());
        // One of them answers.
        held.pop();
        folders.go(Some(directory.path().to_owned()), None);
        assert_eq!(settled(&mut folders), FolderStatus::Ready);
        assert_eq!(folders.chosen().as_deref(), Some(directory.path()));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn drives_come_from_the_mounts_below_their_usual_places() {
        let mounts = b"proc /proc proc rw 0 0\n\
            /dev/mmcblk0p1 /run/media/deck/My\\040Games\\134 ext4 rw 0 0\n\
            /dev/sda1 /mnt/usb ext4 rw 0 0\n\
            /dev/sda1 /mnt/usb ext4 rw 0 0\n\
            tmpfs /mntother tmpfs rw 0 0\n\
            /dev/sdb1 / ext4 rw 0 0\n";
        assert_eq!(
            removable(mounts),
            ["/mnt/usb", "/run/media/deck/My Games\\"].map(PathBuf::from)
        );
    }
}
