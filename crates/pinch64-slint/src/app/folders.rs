// SPDX-License-Identifier: GPL-3.0-or-later

//! Choose the games folder with a gamepad, which can't work the system's
//! folder window. Folders are read on threads that nothing joins, because a
//! dead network drive can hold one for minutes.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use pinch64_player::library::is_candidate;
use slint::{ComponentHandle, ModelRc, SharedString, StandardListViewItem, VecModel};

use super::Desktop;
use crate::{AppWindow, FolderAction, FolderStatus, FolderView, PlayerMessages};

/// Folders that may be read at once. One on a dead drive can hang, and stays
/// counted after the player left it.
const READERS: usize = 16;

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

/// Where a read leaves its answer.
type Answer = Mutex<Option<io::Result<Listing>>>;
type Slot = Arc<Answer>;

pub(super) struct Folders {
    wake: Arc<dyn Fn() + Send + Sync>,
    /// The folder on show, or none for the places to start from.
    at: Option<PathBuf>,
    /// The folder to select once its row is there.
    from: Option<PathBuf>,
    rows: Vec<Row>,
    slot: Option<Slot>,
    /// The reads that have not ended, also of folders that were left.
    readers: Vec<(PathBuf, Weak<Answer>)>,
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
        self.readers.retain(|(_, slot)| slot.strong_count() > 0);
        if let Some(folder) = &self.at {
            // Back in a folder that still does not answer: keep waiting.
            let reading = self.readers.iter().find(|(busy, _)| busy == folder);
            self.slot = reading.and_then(|(_, slot)| slot.upgrade());
            if self.slot.is_some() {
                return;
            }
            if self.readers.len() >= READERS {
                self.view.status = FolderStatus::Busy;
                return;
            }
        }
        let slot = Slot::default();
        let (at, answer, wake) = (self.at.clone(), slot.clone(), self.wake.clone());
        let started = std::thread::Builder::new()
            .name("folder list".into())
            .spawn(move || {
                let listing = match at {
                    Some(folder) => read(&folder),
                    None => Ok(Listing {
                        rows: places(),
                        games: 0,
                    }),
                };
                *answer.lock().unwrap_or_else(PoisonError::into_inner) = Some(listing);
                drop(answer);
                wake();
            });
        if started.is_err() {
            self.view.status = FolderStatus::Unreadable;
            return;
        }
        // The places don't touch the drives, so they are always there to go to.
        if let Some(folder) = &self.at {
            self.readers.push((folder.clone(), Arc::downgrade(&slot)));
        }
        self.slot = Some(slot);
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
        // This answer is used up, so nothing may wait for it again.
        self.slot = None;
        self.readers
            .retain(|(folder, _)| Some(folder) != self.at.as_ref());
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

/// This touches nothing in the folder, because a single dead drive in it, or
/// at the end of a link, would hide the rest. So a link counts as a folder
/// unless its name is a game's, and may turn out not to open.
fn read(folder: &Path) -> io::Result<Listing> {
    let mut listing = Listing::default();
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
        if kind.is_dir() || kind.is_symlink() && !is_candidate(&path) {
            listing.rows.push((Name::Own(name), path));
        } else {
            listing.games += usize::from(is_candidate(&path));
        }
    }
    listing.rows.sort_by_cached_key(|(name, path)| {
        let Name::Own(name) = name else {
            unreachable!("a folder has a name of its own")
        };
        (name.to_lowercase(), path.clone())
    });
    Ok(listing)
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
    read(Path::new("/Volumes"))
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
        let listing = read(directory.path()).unwrap();
        let rows = ["Alpha", "beta", "folder.z64"].map(|name| (Name::Own(name.into()), at(name)));
        assert_eq!(listing.rows, rows);
        assert_eq!(listing.games, 2);
        assert!(read(&at("missing")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn links_are_listed_without_being_followed() {
        use std::os::unix::fs::symlink;
        let directory = tempfile::tempdir().unwrap();
        let at = |name: &str| directory.path().join(name);
        for name in ["gone", "game.z64"] {
            symlink("/nowhere", at(name)).unwrap();
        }
        let listing = read(directory.path()).unwrap();
        assert_eq!(listing.rows, [(Name::Own("gone".into()), at("gone"))]);
        assert_eq!(listing.games, 1);
    }

    #[test]
    fn a_folder_that_does_not_answer_holds_up_no_other() {
        let directory = tempfile::tempdir().unwrap();
        let healthy = || Some(directory.path().to_owned());
        let mut folders = Folders::new(|| {});
        let settled = |folders: &mut Folders| {
            for _ in 0..2000 {
                folders.observe();
                if folders.view.status != FolderStatus::Reading {
                    return folders.view.status;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            panic!("the folder was never read");
        };
        let dead = |number: usize| PathBuf::from(format!("/dead/{number}"));
        let mut held = vec![Slot::default()];
        folders.readers = vec![(dead(0), Arc::downgrade(&held[0]))];
        // Going back to it often starts no other read.
        for _ in 0..2 * READERS {
            folders.show(Some(dead(0)));
            assert_eq!(folders.view.status, FolderStatus::Reading);
            folders.go(healthy(), None);
            assert_eq!(settled(&mut folders), FolderStatus::Ready);
            assert_eq!(folders.readers.len(), 1);
        }
        // Its answer still arrives.
        folders.go(Some(dead(0)), None);
        *held[0].lock().unwrap() = Some(Ok(Listing::default()));
        assert_eq!(settled(&mut folders), FolderStatus::Ready);

        // Too many of them at once. The starting places are always there.
        held = (0..READERS).map(|_| Slot::default()).collect();
        folders.readers = (0..)
            .map(dead)
            .zip(held.iter().map(Arc::downgrade))
            .collect();
        folders.go(healthy(), None);
        assert_eq!(folders.view.status, FolderStatus::Busy);
        assert_eq!(folders.chosen(), None);
        folders.go(None, None);
        assert_eq!(settled(&mut folders), FolderStatus::Ready);
        assert!(!folders.rows.is_empty());
        held.pop();
        folders.go(healthy(), None);
        assert_eq!(settled(&mut folders), FolderStatus::Ready);
        assert_eq!(folders.chosen(), healthy());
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
