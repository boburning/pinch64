// SPDX-License-Identifier: GPL-3.0-or-later

//! Choose a file or folder with a gamepad, which can't work the system's
//! window for it. Folders are read on threads that nothing joins, because a
//! dead network drive can hold one for minutes.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::{Rc, Weak as RcWeak};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::task::{Context, Poll, Waker};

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

/// The endings of the files to choose from, without their dots.
type Formats = Vec<&'static str>;

/// What to choose.
pub(super) enum Want {
    GamesFolder,
    Folder,
    File(Formats),
}

/// Where a choice goes. The inner value is absent if the player cancelled.
type Reply = Rc<Cell<Option<Option<PathBuf>>>>;

/// What asked, and goes on once there is a reply.
type Asker = Pin<Box<dyn Future<Output = ()>>>;

#[derive(Debug, Default, PartialEq, Eq)]
struct Listing {
    folders: Vec<Row>,
    /// The files to choose from. For a folder, those that may be games.
    files: Vec<Row>,
}

/// Where a read leaves its answer.
type Answer = Mutex<Option<io::Result<Listing>>>;
type Slot = Arc<Answer>;

/// What a read looks for, and where.
type Search = (PathBuf, Option<Formats>);

pub(super) struct Folders {
    asker: Option<Asker>,
    reply: Option<Reply>,
    /// Absent to choose a folder.
    formats: Option<Formats>,
    /// Where the last file was.
    last: Option<PathBuf>,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// The folder on show, or none for the places to start from.
    at: Option<PathBuf>,
    /// The folder to select once its row is there.
    from: Option<PathBuf>,
    rows: Vec<Row>,
    /// How many of the rows are folders. Files follow them.
    folders: usize,
    slot: Option<Slot>,
    /// The reads that have not ended, also of folders that were left.
    readers: Vec<(Search, Weak<Answer>)>,
    revision: u64,
    view: FolderView,
}

impl Folders {
    pub(super) fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            asker: None,
            reply: None,
            formats: None,
            last: None,
            wake: Arc::new(wake),
            at: None,
            from: None,
            rows: Vec::new(),
            folders: 0,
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
    fn show(&mut self, title: SharedString, want: Want, folder: Option<PathBuf>) -> Reply {
        let reply = Reply::default();
        self.reply = Some(reply.clone());
        self.view = FolderView {
            showing: true,
            title,
            files: matches!(want, Want::File(_)),
            games: matches!(want, Want::GamesFolder),
            ..FolderView::default()
        };
        self.formats = match want {
            Want::File(formats) => Some(formats),
            Want::GamesFolder | Want::Folder => None,
        };
        let last = self.last.clone().filter(|_| self.formats.is_some());
        self.go(last.or(folder), None);
        reply
    }

    fn answer(&mut self, choice: Option<PathBuf>) {
        if let Some(reply) = self.reply.take() {
            reply.set(Some(choice));
        }
        self.view = FolderView::default();
        self.slot = None;
        self.rows = Vec::new();
    }

    /// Close the list without telling what asked, which is over too.
    pub(super) fn abandon(&mut self) {
        self.asker = None;
        self.answer(None);
    }

    fn go(&mut self, at: Option<PathBuf>, from: Option<PathBuf>) {
        self.view.folder = match &at {
            Some(folder) => folder.to_string_lossy().as_ref().into(),
            None => SharedString::default(),
        };
        (self.at, self.from) = (at, from);
        self.rows.clear();
        self.folders = 0;
        self.view.count = 0;
        self.view.selected = -1;
        self.view.entered_first = false;
        self.view.status = FolderStatus::Reading;
        self.renew();
        self.slot = None;
        self.readers.retain(|(_, slot)| slot.strong_count() > 0);
        if let Some(folder) = &self.at {
            // Back in a folder that still does not answer: keep waiting.
            let reading = self
                .readers
                .iter()
                .find(|((busy, formats), _)| busy == folder && *formats == self.formats);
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
        let formats = self.formats.clone();
        let started = std::thread::Builder::new()
            .name("folder list".into())
            .spawn(move || {
                let listing = match at {
                    Some(folder) => read(&folder, formats.as_deref()),
                    None => Ok(Listing {
                        folders: places(),
                        files: Vec::new(),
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
            let search = (folder.clone(), self.formats.clone());
            self.readers.push((search, Arc::downgrade(&slot)));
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
        let Some((_, path)) = self.rows.get(row) else {
            return;
        };
        let path = path.clone();
        if row < self.folders {
            self.go(Some(path), None);
            self.view.entered_first = row == 0;
        } else {
            self.last = self.at.clone();
            self.answer(Some(path));
        }
    }

    /// The folder on show, once it could be read.
    fn chosen(&self) -> Option<PathBuf> {
        self.at
            .clone()
            .filter(|_| self.view.status == FolderStatus::Ready && self.formats.is_none())
    }

    fn observe(&mut self) {
        let listing = self
            .slot
            .as_ref()
            .and_then(|slot| slot.lock().unwrap_or_else(PoisonError::into_inner).take());
        let Some(listing) = listing else { return };
        // This answer is used up, so nothing may wait for it again.
        self.slot = None;
        self.readers.retain(|((folder, formats), _)| {
            Some(folder) != self.at.as_ref() || *formats != self.formats
        });
        match listing {
            Ok(listing) => {
                self.view.count = i32::try_from(listing.files.len()).unwrap_or(i32::MAX);
                self.folders = listing.folders.len();
                self.rows = listing.folders;
                if self.formats.is_some() {
                    self.rows.extend(listing.files);
                }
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
        let previous = ui.get_folders();
        let first_projection = previous.key != self.view.key;
        self.observe();
        // An immediate answer renames the focused row in place. Only add
        // its name to the live result if Reading first cleared the list.
        if first_projection && self.view.status == FolderStatus::Ready {
            self.view.entered_first = false;
        }
        if previous == self.view {
            return false;
        }
        let text = ui.global::<PlayerMessages>();
        let rows = self
            .rows
            .iter()
            .enumerate()
            .map(|(row, (name, _))| {
                StandardListViewItem::from(match name {
                    Name::Home => text.get_home_folder(),
                    Name::Computer => text.get_whole_computer(),
                    // Among files, a folder says what it is.
                    Name::Own(name) if self.view.files && row < self.folders => {
                        text.invoke_folder_row(name.into())
                    }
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
/// unless its name is that of a file to choose, and may turn out not to open.
fn read(folder: &Path, formats: Option<&[&str]>) -> io::Result<Listing> {
    let wanted = |path: &Path| match formats {
        None => is_candidate(path),
        Some(formats) => path
            .extension()
            .and_then(std::ffi::OsStr::to_str)
            .is_some_and(|ending| formats.iter().any(|it| ending.eq_ignore_ascii_case(it))),
    };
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
        if !kind.is_dir() && wanted(&path) {
            listing.files.push((Name::Own(name), path));
        } else if kind.is_dir() || kind.is_symlink() {
            listing.folders.push((Name::Own(name), path));
        }
    }
    for rows in [&mut listing.folders, &mut listing.files] {
        rows.sort_by_cached_key(|(_, path)| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            (name.to_lowercase(), path.clone())
        });
    }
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
    read(Path::new("/Volumes"), None)
        .map(|volumes| volumes.folders.into_iter().map(|(_, path)| path).collect())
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

/// Ask for a file or folder, in a task that `Desktop::spawn_asker` started
/// for a gamepad.
pub(super) async fn ask(
    state: &RcWeak<RefCell<Desktop>>,
    ui: &AppWindow,
    title: SharedString,
    want: Want,
) -> Option<PathBuf> {
    let reply = {
        let state = state.upgrade()?;
        let mut desktop = state.borrow_mut();
        if desktop.closing {
            return None;
        }
        let games = desktop.library.folder().map(Path::to_owned);
        let reply = desktop.folders.show(title, want, games);
        desktop.publish_keys();
        desktop.observe(ui, false);
        reply
    };
    std::future::poll_fn(|_| match reply.take() {
        Some(choice) => Poll::Ready(choice),
        None => Poll::Pending,
    })
    .await
}

/// Share only the display between visits. Holding a Winit window here
/// would also keep a hidden Slint window on screen.
#[cfg(target_os = "linux")]
pub(super) fn wayland_dialogs() -> Arc<std::sync::OnceLock<rfd::WaylandDisplay>> {
    use slint::winit_030::{
        invoke_from_active_event_loop, winit::platform::wayland::ActiveEventLoopExtWayland,
    };

    let dialogs = Arc::new(std::sync::OnceLock::new());
    let target = dialogs.clone();
    // Headless backends need no Winit display. Ordinary parenting still
    // works if no active event loop is available.
    let _ = invoke_from_active_event_loop(move |event_loop| {
        if event_loop.is_wayland() {
            let _ = target.set(rfd::WaylandDisplay::new(event_loop.owned_display_handle()));
        }
    });
    dialogs
}

pub(super) async fn dialog(
    _state: &RcWeak<RefCell<Desktop>>,
    ui: &AppWindow,
) -> rfd::AsyncFileDialog {
    #[cfg(target_os = "linux")]
    {
        use slint::winit_030::WinitWindowAccessor;

        let display = _state
            .upgrade()
            .and_then(|state| state.borrow().wayland_dialogs.get().cloned());
        // winit_window() can wait for a hidden window to be shown again.
        if let Some(display) = display
            && ui.window().has_winit_window()
            && let Ok(window) = ui.window().winit_window().await
        {
            return rfd::AsyncFileDialog::new().set_wayland_parent(&display, window);
        }
    }
    rfd::AsyncFileDialog::new().set_parent(&ui.window().window_handle())
}

/// Ask for a folder, for a gamepad or in the system's window.
pub(super) async fn pick_folder(
    state: &RcWeak<RefCell<Desktop>>,
    ui: &AppWindow,
    gamepad: bool,
    title: SharedString,
    want: Want,
) -> Option<PathBuf> {
    if gamepad {
        return ask(state, ui, title, want).await;
    }
    let folder = dialog(state, ui)
        .await
        .set_title(title.as_str())
        .pick_folder()
        .await?;
    Some(folder.path().to_owned())
}

impl Desktop {
    /// The system's own window for files is open.
    pub(super) fn native_picker(&self) -> bool {
        self.picking && !self.folders.showing()
    }

    /// Start a task that asks for files. One for a gamepad only waits for the
    /// list here, so it goes on when `folder_action` gives it a choice.
    pub(super) fn spawn_asker(
        state: &Rc<RefCell<Self>>,
        gamepad: bool,
        task: impl Future<Output = ()> + 'static,
    ) -> Result<(), ()> {
        if !gamepad {
            return slint::spawn_local(task).map(|_| ()).map_err(|_| ());
        }
        state.borrow_mut().folders.asker = Some(Box::pin(task));
        Self::resume_asker(state);
        Ok(())
    }

    /// The task borrows the desktop, so nothing else may.
    fn resume_asker(state: &Rc<RefCell<Self>>) {
        let asker = state.borrow_mut().folders.asker.take();
        if let Some(mut asker) = asker
            && asker
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        {
            state.borrow_mut().folders.asker = Some(asker);
        }
    }

    pub(super) fn folder_action(
        state: &Rc<RefCell<Self>>,
        ui: &AppWindow,
        action: FolderAction,
        row: i32,
        key: &str,
    ) {
        let mut desktop = state.borrow_mut();
        let folders = &mut desktop.folders;
        if !folders.showing() || folders.view.key != key {
            return;
        }
        match action {
            FolderAction::Back => folders.answer(None),
            FolderAction::Up => folders.up(),
            FolderAction::Places => folders.go(None, None),
            FolderAction::Enter => {
                if let Ok(row) = usize::try_from(row) {
                    folders.enter(row);
                }
            }
            FolderAction::Use => {
                if let Some(folder) = folders.chosen() {
                    folders.answer(Some(folder));
                }
            }
        }
        if desktop.folders.showing() {
            desktop.observe(ui, false);
        } else {
            drop(desktop);
            Self::resume_asker(state);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(slint_inspection)]
    fn a_folder_result_names_the_first_file_only_after_the_list_was_cleared() {
        use i_slint_backend_testing::{AccessibleLiveness, ElementHandle};

        i_slint_backend_testing::init_no_event_loop();
        let ui = AppWindow::new().unwrap();
        ui.show().unwrap();
        let mut folders = Folders::new(|| {});
        folders.formats = Some(vec!["gb"]);
        folders.view.showing = true;
        folders.view.files = true;
        for delayed in [false, true] {
            // Supply the same answer before or after projecting the empty list.
            let folder = PathBuf::from("home");
            let slot = Slot::default();
            folders.readers = vec![(
                (folder.clone(), folders.formats.clone()),
                Arc::downgrade(&slot),
            )];
            folders.rows = vec![(Name::Home, folder)];
            folders.folders = 1;
            folders.view.status = FolderStatus::Ready;
            folders.view.folder = "".into();
            folders.view.selected = 0;
            folders.renew();
            folders.project(&ui);
            folders.enter(0);
            if delayed {
                folders.project(&ui);
            }
            *slot.lock().unwrap() = Some(Ok(Listing {
                files: vec![(Name::Own("Probe.gb".into()), "home/Probe.gb".into())],
                ..Default::default()
            }));
            folders.project(&ui);
            let expected = if delayed {
                "1 file to choose\nProbe.gb"
            } else {
                "1 file to choose"
            };
            assert!(
                ElementHandle::find_by_accessible_label(&ui, expected)
                    .any(|e| e.accessible_live_region() == Some(AccessibleLiveness::Polite)),
                "{expected}"
            );
        }
        ui.hide().unwrap();
    }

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
        let listing = read(directory.path(), None).unwrap();
        let rows = ["Alpha", "beta", "folder.z64"].map(|name| (Name::Own(name.into()), at(name)));
        assert_eq!(listing.folders, rows);
        assert_eq!(listing.files.len(), 2);
        // Another kind of file, whatever its case.
        let listing = read(directory.path(), Some(&["TXT", "zip"])).unwrap();
        let files = ["notes.txt", "two.ZIP"].map(|name| (Name::Own(name.into()), at(name)));
        assert_eq!(listing.files, files);
        assert_eq!(listing.folders.len(), 3);
        assert!(read(&at("missing"), None).is_err());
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
        let listing = read(directory.path(), None).unwrap();
        assert_eq!(listing.folders, [(Name::Own("gone".into()), at("gone"))]);
        assert_eq!(listing.files.len(), 1);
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
        let search = |number| (dead(number), None);
        let mut held = vec![Slot::default()];
        folders.readers = vec![(search(0), Arc::downgrade(&held[0]))];
        // Going back to it often starts no other read.
        for _ in 0..2 * READERS {
            folders.go(Some(dead(0)), None);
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
            .map(search)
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
