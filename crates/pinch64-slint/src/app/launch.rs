// SPDX-License-Identifier: GPL-3.0-or-later

//! Each picker owns one launch request. Neither the next picker, a dropped
//! file nor a command-line game can inherit its save timing or startup state.

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
};

use slint::{ComponentHandle, SharedString, winit_030::WinitWindowAccessor};

use pinch64_player::{AddOn, CheatFile, Pending, Phase, Played, Problem, SwitchIdentity};

use super::Desktop;
use super::folders::{self, Want};
use crate::{AppWindow, PlayerMessages, RoomMessages, SetupAction};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Launch {
    Play,
    Patched,
    Cheats,
    // The game for the cheats chosen from their list.
    CheatGame,
    Paused,
    Buffered,
    Import,
    Restore,
    Cards,
    // The controller whose Transfer Pak receives the cartridge, from 0.
    GameBoy(usize),
    // The game for a room with another player.
    HostRoom,
    JoinRoom,
    // The cheats that a room is hosted with.
    RoomCheats,
}

/// What asked for a file.
pub(super) enum Pick {
    Play,
    /// The rest for a dropped patch or cheat file.
    Dropped(PathBuf),
    Setup(SetupAction, SharedString),
    /// The room panel, which holds the room to open.
    Room(Launch),
}

impl Launch {
    fn room(self) -> bool {
        matches!(self, Self::HostRoom | Self::JoinRoom)
    }

    /// Starts playing, and Home lists the game after that.
    fn ordinary(self) -> bool {
        matches!(
            self,
            Self::Play | Self::Patched | Self::Cheats | Self::CheatGame
        )
    }
}

/// `--fullscreen`: the command-line game enters fullscreen when its
/// session starts. Fullscreen needs a session, so the window waits for one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum StartFullscreen {
    #[default]
    Off,
    /// The command-line open is about to start.
    Asked,
    /// The command-line open is under way.
    Opening,
}

impl StartFullscreen {
    /// The command-line open was accepted, before its first observation.
    pub(super) fn accepted(&mut self) {
        if *self == Self::Asked {
            *self = Self::Opening;
        }
    }

    /// Follow one observation. True once, when the session starts.
    pub(super) fn observe(&mut self, phase: Phase, pending: Pending) -> bool {
        match (*self, phase) {
            (Self::Off, _) => return false,
            (_, Phase::Playing | Phase::Paused) => {
                *self = Self::Off;
                return true;
            }
            // A game that stopped at once shows its problem in a window.
            (_, Phase::Interrupted) => *self = Self::Off,
            (_, Phase::Home) if pending != Pending::None => *self = Self::Opening,
            // The open failed or was cancelled.
            (Self::Opening, Phase::Home) => *self = Self::Off,
            (Self::Asked, Phase::Home) => {}
        }
        false
    }
}

// A drop can precede the startup timer, or follow a failed command-line
// open before the first redraw. Only the command-line request may wait.
pub(super) enum GameOpen {
    CommandLine,
    Drop,
    /// Chosen from the recent games or the games folder.
    Listed,
    /// Continue on a recent game, with the digest it was played with.
    LeftOff([u8; 32]),
    /// Start over on a recent game.
    Beginning,
    /// Open only the content checked while the departing game was paused.
    Switch {
        identity: SwitchIdentity,
        left_off: Option<[u8; 32]>,
    },
    Picker(Launch),
}

impl GameOpen {
    fn plan(self, awaiting_window: bool) -> (Launch, bool) {
        match self {
            Self::CommandLine => (Launch::Play, awaiting_window),
            Self::Drop
            | Self::Listed
            | Self::LeftOff(_)
            | Self::Beginning
            | Self::Switch { .. } => (Launch::Play, false),
            Self::Picker(mode) => (mode, false),
        }
    }

    /// Whether this is a file the player just named, not a game that Pinch64
    /// lists.
    fn just_named(&self) -> bool {
        match self {
            Self::CommandLine | Self::Drop | Self::Picker(_) => true,
            Self::Listed | Self::LeftOff(_) | Self::Beginning | Self::Switch { .. } => false,
        }
    }

    /// Whether the game starts where the player chose for games that open.
    fn as_chosen(&self) -> bool {
        match self {
            Self::CommandLine | Self::Drop | Self::Listed => true,
            Self::LeftOff(_) | Self::Beginning | Self::Switch { .. } => false,
            Self::Picker(mode) => mode.ordinary(),
        }
    }
}

// Hold paths only until the one picker transaction ends. Import never asks
// the worker to open the game if either selection was cancelled.
pub(super) enum Selection {
    Game(PathBuf),
    With {
        game: PathBuf,
        add_on: AddOn,
    },
    Room {
        game: PathBuf,
        patch: Option<PathBuf>,
    },
    /// A file with named cheats to choose from first.
    Cheats(PathBuf, CheatFile),
    /// A file whose cheats have no names, to host a room with.
    AllCheats(PathBuf),
    /// A cheat file that no choice makes usable.
    Unusable(Problem),
    Import {
        game: PathBuf,
        /// Imports into the game this patch makes, not the game itself.
        patch: Option<PathBuf>,
        source: PathBuf,
    },
    Restore(PathBuf),
    Cards(PathBuf),
    GameBoy(PathBuf),
}

/// Who asks for files, and how.
struct Files<'a> {
    ui: &'a AppWindow,
    desktop: &'a std::rc::Weak<RefCell<Desktop>>,
    /// With the list for gamepads instead of the system's window.
    gamepad: bool,
}

impl Files<'_> {
    async fn pick(
        &self,
        title: SharedString,
        filter: SharedString,
        formats: &[&'static str],
    ) -> Option<PathBuf> {
        if self.gamepad {
            return folders::ask(self.desktop, self.ui, title, Want::File(formats.to_vec())).await;
        }
        let all = self.ui.global::<PlayerMessages>().get_all_files();
        let file = folders::dialog(self.desktop, self.ui)
            .await
            .set_title(title.as_str())
            .add_filter(filter.as_str(), formats)
            .add_filter(all.as_str(), &["*"])
            .pick_file()
            .await?;
        Some(file.path().to_owned())
    }
}

const GAMES: [&str; 5] = ["z64", "n64", "v64", "zip", "7z"];
const PATCHES: [&str; 2] = ["bps", "BPS"];
const CHEATS: [&str; 4] = ["txt", "TXT", "cht", "CHT"];
/// Patches that Pinch64 can't use, so that it can say so.
const OTHER_PATCHES: [&str; 7] = ["ips", "ups", "xdelta", "vcdiff", "ppf", "aps", "rup"];
/// Saves and memory cards, which Game setup imports.
const SAVES: [&str; 6] = ["sav", "eep", "sra", "fla", "srm", "mpk"];

fn is_any(path: &Path, kinds: &[&str]) -> bool {
    path.extension().is_some_and(|extension| {
        kinds
            .iter()
            .any(|kind| extension.eq_ignore_ascii_case(kind))
    })
}

/// A folder. This waits for the drive, so ask only about a path the player
/// just named. A name that games have isn't looked up at all.
pub(super) fn is_folder(path: &Path) -> bool {
    !is_any(path, &GAMES) && path.is_dir()
}

fn is_patch(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("bps"))
}

fn is_cheat_file(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        CHEATS
            .iter()
            .any(|kind| extension.eq_ignore_ascii_case(kind))
    })
}

/// A file that starts together with a game, which Home asks for next.
pub(super) fn needs_game(path: &Path) -> bool {
    is_patch(path) || is_cheat_file(path)
}

/// The message for a file that can't start on its own, although it isn't a
/// broken game: a patch or cheat file that still needs its game, a patch of
/// another kind, a save or a folder.
fn not_a_game(ui: &AppWindow, path: &Path) -> Option<SharedString> {
    let text = ui.global::<PlayerMessages>();
    if is_folder(path) {
        return Some(text.get_folder_alone());
    }
    if is_patch(path) {
        return Some(text.get_patch_alone());
    }
    if is_cheat_file(path) {
        return Some(text.get_cheats_alone());
    }
    if is_any(path, &OTHER_PATCHES) {
        return Some(text.get_patch_kind());
    }
    is_any(path, &SAVES).then(|| text.get_save_alone())
}

/// Ask for the game that a patch is for.
async fn choose_patch_game(files: &Files<'_>) -> Option<PathBuf> {
    if files.desktop.upgrade()?.borrow().closing {
        return None;
    }
    let text = files.ui.global::<PlayerMessages>();
    files
        .pick(text.get_patch_game_title(), text.get_game_filter(), &GAMES)
        .await
}

/// Ask for a game, or for a patch and then the game it is for.
async fn choose_patchable(
    files: &Files<'_>,
    title: SharedString,
) -> Option<(PathBuf, Option<PathBuf>)> {
    let text = files.ui.global::<PlayerMessages>();
    let either = [&GAMES[..], &PATCHES[..]].concat();
    let chosen = files
        .pick(title, text.get_patchable_filter(), &either)
        .await?;
    if !is_patch(&chosen) {
        return Some((chosen, None));
    }
    let game = choose_patch_game(files).await?;
    Some((game, Some(chosen)))
}

/// Ask for the game that these cheats are for.
async fn choose_cheat_game(
    files: &Files<'_>,
    file: PathBuf,
    on: Option<Vec<String>>,
) -> Option<Selection> {
    let title = files.ui.global::<PlayerMessages>().get_cheats_game_title();
    let (game, patch) = choose_patchable(files, title).await?;
    let add_on = AddOn::Cheats { file, on, patch };
    Some(Selection::With { game, add_on })
}

/// Go on from a cheat file: to its named cheats, or else to the game.
async fn choose_cheats(files: &Files<'_>, file: PathBuf, room: bool) -> Option<Selection> {
    // On Auto the game decides, so its start checks the codes again.
    // A room is always on Auto.
    let expansion_pak = {
        let desktop = files.desktop.upgrade()?;
        let desktop = desktop.borrow();
        if desktop.closing {
            return None;
        }
        room || desktop.view.requested_expansion != Some(false)
    };
    match pinch64_player::cheat_file(&file, expansion_pak) {
        Err(problem) => Some(Selection::Unusable(problem)),
        Ok(cheats) if !cheats.cheats().is_empty() => Some(Selection::Cheats(file, cheats)),
        Ok(_) if room => Some(Selection::AllCheats(file)),
        Ok(_) => choose_cheat_game(files, file, None).await,
    }
}

/// Go on from what was dropped on Home or chosen in Open game.
async fn choose_to_play(files: &Files<'_>, dropped: Option<PathBuf>) -> Option<Selection> {
    let chosen = match dropped {
        Some(file) => file,
        None => {
            let text = files.ui.global::<PlayerMessages>();
            let all = [&GAMES[..], &PATCHES[..], &CHEATS[..]].concat();
            files
                .pick(text.get_open_title(), text.get_open_filter(), &all)
                .await?
        }
    };
    if is_cheat_file(&chosen) {
        return choose_cheats(files, chosen, false).await;
    }
    if !is_patch(&chosen) {
        return Some(Selection::Game(chosen));
    }
    let game = choose_patch_game(files).await?;
    let add_on = AddOn::Patch(chosen);
    Some(Selection::With { game, add_on })
}

async fn choose(files: &Files<'_>, mode: Launch, dropped: Option<PathBuf>) -> Option<Selection> {
    let &Files { ui, desktop, .. } = files;
    let text = ui.global::<PlayerMessages>();
    let title = match mode {
        Launch::Play => return choose_to_play(files, dropped).await,
        Launch::Paused => text.get_paused_title(),
        Launch::Buffered => text.get_buffered_title(),
        Launch::HostRoom | Launch::JoinRoom => {
            let text = ui.global::<RoomMessages>();
            let title = match mode {
                Launch::HostRoom => text.get_host_title(),
                _ => text.get_join_title(),
            };
            let (game, patch) = choose_patchable(files, title).await?;
            return Some(Selection::Room { game, patch });
        }
        Launch::Cards => {
            let file = files
                .pick(
                    text.get_cards_title(),
                    text.get_cards_filter(),
                    &["mpk", "raw", "srm"],
                )
                .await?;
            return Some(Selection::Cards(file));
        }
        Launch::GameBoy(port) => {
            let rom = files
                .pick(
                    text.invoke_game_boy_title(port as i32 + 1),
                    text.get_game_boy_filter(),
                    &["gb", "gbc", "cgb", "sgb", "zip"],
                )
                .await?;
            return Some(Selection::GameBoy(rom));
        }
        Launch::Restore => {
            let card = files
                .pick(
                    text.get_restore_title(),
                    text.get_card_filter(),
                    &["mpk", "raw"],
                )
                .await?;
            return Some(Selection::Restore(card));
        }
        Launch::Patched => {
            let patch = files
                .pick(text.get_patch_title(), text.get_patch_filter(), &PATCHES)
                .await?;
            let game = choose_patch_game(files).await?;
            let add_on = AddOn::Patch(patch);
            return Some(Selection::With { game, add_on });
        }
        Launch::Cheats | Launch::RoomCheats => {
            let file = files
                .pick(text.get_cheats_title(), text.get_cheats_filter(), &CHEATS)
                .await?;
            return choose_cheats(files, file, mode == Launch::RoomCheats).await;
        }
        Launch::CheatGame => {
            let (file, on) = desktop.upgrade()?.borrow().setup.chosen_cheats()?;
            return choose_cheat_game(files, file, Some(on)).await;
        }
        Launch::Import => {
            let save = files
                .pick(
                    text.get_import_title(),
                    text.get_save_filter(),
                    &["sav", "raw", "eep", "sra", "fla", "srm"],
                )
                .await?;
            if desktop.upgrade()?.borrow().closing {
                return None;
            }
            let (game, patch) = choose_patchable(files, text.get_match_title()).await?;
            return Some(Selection::Import {
                game,
                patch,
                source: save,
            });
        }
    };
    let game = files.pick(title, text.get_game_filter(), &GAMES).await?;
    Some(Selection::Game(game))
}

pub(super) fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// What the window calls a game, which also names its patch and cheat file.
pub(super) fn game_name(ui: &AppWindow, game: &str, add_on: Option<&AddOn>) -> SharedString {
    let name = |file: fn(&AddOn) -> Option<&Path>| {
        let file = add_on.and_then(file).map(file_name);
        file.unwrap_or_default().into()
    };
    ui.global::<PlayerMessages>().invoke_game_name(
        game.into(),
        name(AddOn::patch),
        name(AddOn::cheats),
    )
}

impl Desktop {
    /// A launcher names no cheats, so it gets the player's last choice.
    fn last_cheats(&self, game: &Path, add_on: &mut Option<AddOn>) {
        let last = add_on
            .as_ref()
            .and_then(|files| self.recents.cheats_of(game, files));
        if let Some(AddOn::Cheats { on, .. }) = add_on {
            *on = last;
        }
    }

    /// A game to open, as the recent games name it.
    fn asked(&self, path: PathBuf, add_on: Option<AddOn>, source: &GameOpen) -> Played {
        let mut game = Played::new(path, add_on);
        if !matches!(
            source,
            GameOpen::Listed | GameOpen::LeftOff(_) | GameOpen::Beginning | GameOpen::Switch { .. }
        ) {
            game = game.settled(&self.profile);
        }
        if matches!(source, GameOpen::CommandLine) {
            self.last_cheats(&game.path, &mut game.add_on);
        }
        if let Some(recent) = self.recents.games().iter().find(|known| known.is(&game)) {
            game.transfers = recent.transfers.clone();
            if game.transfers.iter().any(Option::is_some) {
                game.digest = recent.digest;
                game.member = recent.member;
                game.patched = recent.patched;
            }
        }
        game
    }

    /// Open a game, with a patch and cheats if it has any.
    pub(super) fn open(
        &mut self,
        ui: &AppWindow,
        path: PathBuf,
        add_on: Option<AddOn>,
        source: GameOpen,
    ) -> bool {
        if !self.idle() {
            return false;
        }
        if add_on.is_none()
            && source.just_named()
            && let Some(message) = not_a_game(ui, &path)
        {
            self.message = message;
            self.observe(ui, false);
            return false;
        }
        let game = self.asked(path, add_on, &source);
        let Played { path, add_on, .. } = game.clone();
        let name = game_name(ui, &file_name(&path), add_on.as_ref());
        self.message = SharedString::default();
        let command_line = matches!(source, GameOpen::CommandLine);
        let played = match source {
            GameOpen::LeftOff(played) => Some(played),
            GameOpen::Switch { left_off, .. } => left_off,
            _ => None,
        };
        let checked = match source {
            GameOpen::Switch { identity, .. } => Some(identity),
            _ => None,
        };
        let chosen = source.as_chosen();
        let (launch, wait) = source.plan(self.awaiting_window);
        let accepted = if launch.ordinary() {
            use pinch64_player::RecentStart;
            let start = if let Some(identity) = checked {
                RecentStart::Switch {
                    identity,
                    left_off: played,
                }
            } else if chosen {
                RecentStart::Chosen { startup: wait }
            } else if let Some(played) = played {
                RecentStart::Continue(played)
            } else {
                RecentStart::Beginning
            };
            self.player
                .open_recent(game.clone(), self.profile.clone(), start)
        } else {
            self.player
                .open(path, self.profile.clone(), true, launch == Launch::Buffered)
        };
        if accepted {
            // Only an ordinary start is a game to come back to.
            self.recents.opening(launch.ordinary().then_some(game));
            self.recovery = None;
            self.going_on = chosen || played.is_some();
            self.setup.launched(launch);
            ui.set_game_name(name);
            self.ensure_timer(ui);
            // Its failure can be published before the observation below.
            if command_line {
                self.start_fullscreen.accepted();
                self.exit_after.accepted();
            }
        } else {
            self.message = ui.global::<PlayerMessages>().get_open_failed();
        }
        self.observe(ui, false);
        accepted
    }

    pub(super) fn pick(state: &Rc<RefCell<Self>>, ui: &AppWindow, asked: Pick) {
        let mut desktop = state.borrow_mut();
        if desktop.closing || desktop.picking {
            return;
        }
        let mut dropped = None;
        let mode = match asked {
            Pick::Setup(SetupAction::CheatGame, key) if desktop.setup.for_room() => {
                desktop.use_room_cheats(ui, &key);
                return;
            }
            Pick::Setup(action, key) => {
                let desktop = &mut *desktop;
                let Some(mode) = desktop.setup.begin_launch(&desktop.view, action, key) else {
                    return;
                };
                mode
            }
            Pick::Play if desktop.idle() => Launch::Play,
            Pick::Dropped(path) if desktop.idle() => {
                dropped = Some(path);
                Launch::Play
            }
            Pick::Play | Pick::Dropped(_) => return,
            Pick::Room(mode) => mode,
        };
        desktop.picking = true;
        // A canceled chooser must not dismiss a storage warning. Replace
        // the previous result only when the worker accepts a new request.
        desktop.message = SharedString::default();
        desktop.menu.invalidate();
        desktop.publish_keys();
        desktop.observe(ui, false);
        let gamepad = ui.get_by_gamepad();
        if !gamepad && !ui.window().has_winit_window() {
            desktop.finish_pick(ui, mode, Err(()));
            return;
        }
        drop(desktop);
        // rfd copies the raw handles. Retain the actual owner until the dialog
        // resolves. Closing the window during a pick invalidates the selection.
        let parent = ui.clone_strong();
        let weak = Rc::downgrade(state);
        let task = Self::spawn_asker(state, gamepad, async move {
            let files = Files {
                ui: &parent,
                desktop: &weak,
                gamepad,
            };
            let file = choose(&files, mode, dropped).await;
            if let Some(state) = weak.upgrade() {
                state.borrow_mut().finish_pick(&parent, mode, Ok(file));
            }
        });
        if task.is_err() {
            state.borrow_mut().finish_pick(ui, mode, Err(()));
        }
    }

    fn finish_pick(&mut self, ui: &AppWindow, mode: Launch, file: Result<Option<Selection>, ()>) {
        self.picking = false;
        self.menu.invalidate();
        if mode == Launch::RoomCheats {
            if !self.closing {
                self.finish_room_cheats(ui, file);
            }
        } else if mode.room() {
            if !self.closing {
                let game = file.map(|file| match file {
                    Some(Selection::Room { game, patch }) => Some((game, patch)),
                    _ => None,
                });
                self.finish_room_pick(ui, game);
            }
        } else if !self.closing
            && (mode == Launch::Play || self.setup.finish_launch(&self.view, &file))
        {
            match file {
                Ok(Some(Selection::Cards(source))) => self.import_cards(source),
                Ok(Some(Selection::GameBoy(rom))) => self.insert_game_boy(rom),
                Ok(Some(Selection::Game(path))) if self.idle() => {
                    self.open(ui, path, None, GameOpen::Picker(mode));
                    return;
                }
                Ok(Some(Selection::With { game, add_on })) if self.idle() => {
                    self.open(ui, game, Some(add_on), GameOpen::Picker(mode));
                    return;
                }
                Ok(Some(Selection::Cheats(file, cheats))) => {
                    let file = pinch64_player::settle(&self.profile, &file);
                    let on = self.recents.cheats_on(&file);
                    if mode == Launch::Play {
                        self.setup.choose_home_cheats(&self.view, file, &cheats, on);
                    } else {
                        self.setup.choose_cheats(&self.view, file, &cheats, on);
                    }
                }
                Ok(Some(Selection::Unusable(problem))) => {
                    // Only what Game setup asked for goes back to it.
                    if mode != Launch::Play {
                        self.setup.return_home();
                    }
                    self.message = super::problem_message(ui, problem);
                }
                Ok(Some(Selection::Import {
                    game,
                    patch,
                    source,
                })) if self.idle() => {
                    self.import_save(ui, source, game, patch);
                    return;
                }
                Ok(Some(Selection::Restore(source))) if self.idle() => {
                    self.restore_card(ui, source);
                    return;
                }
                Err(()) if mode == Launch::Play => {
                    self.message = ui.global::<PlayerMessages>().get_picker_failed()
                }
                _ => {}
            }
        }
        self.observe(ui, false);
    }
}

#[test]
fn only_a_bps_file_names_the_patched_game() {
    for name in ["dir/translation.bps", "A.BPS", "game.z64.Bps"] {
        assert!(is_patch(Path::new(name)), "{name}");
    }
    for name in ["game.z64", "bps", "game.bps.zip", "patch.ips", ""] {
        assert!(!is_patch(Path::new(name)), "{name}");
    }
}

#[cfg(slint_inspection)]
#[test]
fn a_dropped_patch_or_cheat_file_asks_for_its_game() {
    use super::drop_site::drop_file;
    use crate::{FolderAction, FolderStatus};

    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let (games, profile) = (root.path().join("games"), root.path().join("profile"));
    std::fs::create_dir(&games).unwrap();
    std::fs::create_dir(&profile).unwrap();
    // Where the list starts.
    pinch64_player::save_folder(&profile, &games, None).unwrap();
    // Neither is a real one, so each start fails and says at what.
    for name in ["game.z64", "hack.bps"] {
        std::fs::write(games.join(name), "not one").unwrap();
    }
    let ui = AppWindow::new().unwrap();
    let startup = crate::startup::Startup {
        profile,
        brand: None,
        game: None,
        portable: false,
        exit_after_game: false,
        fullscreen: false,
        add_on: None,
    };
    let app = Desktop::connect(&ui, startup).unwrap();
    ui.show().unwrap();
    let text = ui.global::<PlayerMessages>();
    let until = |what: &str, done: &dyn Fn() -> bool| {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !done() {
            assert!(std::time::Instant::now() < end, "{what}");
            ui.invoke_observe(false);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    };
    // The list for gamepads, where the backend has no native chooser.
    let choose = |row: i32| {
        until("the folder is read", &|| {
            ui.get_folders().status == FolderStatus::Ready
        });
        ui.invoke_folder_action(FolderAction::Enter, row, ui.get_folders().key);
    };
    ui.set_by_gamepad(true);
    assert!(drop_file(&app, &ui, games.join("hack.bps")));
    assert_eq!(ui.get_folders().title, text.get_patch_game_title());
    // Cancel starts nothing.
    ui.invoke_folder_action(FolderAction::Back, 0, ui.get_folders().key);
    assert!(app.borrow().idle() && ui.get_screen().status.is_empty());

    assert!(drop_file(&app, &ui, games.join("hack.bps")));
    choose(0);
    assert_eq!(ui.get_game_name(), "game.z64 with hack.bps");
    until("the start fails", &|| {
        app.borrow().idle() && !ui.get_screen().status.is_empty()
    });

    // Codes without names go straight on to the game, and named ones to
    // their list first, from which Back leads Home again.
    let cheats = root.path().join("lives.cht");
    std::fs::write(&cheats, "80001000 0063\n").unwrap();
    assert!(drop_file(&app, &ui, cheats.clone()));
    assert_eq!(ui.get_folders().title, text.get_cheats_game_title());
    choose(0);
    assert_eq!(ui.get_game_name(), "game.z64 with lives.cht");
    until("the start fails", &|| {
        app.borrow().idle() && !ui.get_screen().status.is_empty()
    });
    std::fs::write(&cheats, "[Lives]\n80001000 0063\n").unwrap();
    assert!(drop_file(&app, &ui, cheats.clone()));
    assert_eq!(ui.get_setup().page, crate::SetupPage::Cheats);
    ui.invoke_setup_action(
        SetupAction::Back,
        0,
        crate::SetupChoice::Auto,
        ui.get_setup().key,
    );
    assert_eq!(ui.get_setup().page, crate::SetupPage::Closed);
    assert!(app.borrow().idle() && !ui.get_setup().return_focus);
    let list = pinch64_player::cheat_file(&cheats, true).unwrap();
    // A file without any code stays on Home and says why.
    std::fs::write(&cheats, "read me\n").unwrap();
    assert!(drop_file(&app, &ui, cheats.clone()));
    assert_eq!(ui.get_screen().status, text.invoke_cheat_line(1));
    assert!(app.borrow().idle() && !ui.get_setup().return_focus);
    // The same file from Game setup leads back there.
    {
        let desktop = &mut *app.borrow_mut();
        let view = &desktop.view;
        desktop.setup.choose_cheats(view, cheats, &list, None);
    }
    ui.invoke_observe(false);
    ui.invoke_setup_action(
        SetupAction::Back,
        0,
        crate::SetupChoice::Auto,
        ui.get_setup().key,
    );
    assert_eq!(ui.get_setup().page, crate::SetupPage::Overview);
    ui.invoke_setup_action(
        SetupAction::Back,
        0,
        crate::SetupChoice::Auto,
        ui.get_setup().key,
    );

    // Without its game a file says what to do. Other patches can't be used.
    let mut desktop = app.borrow_mut();
    for (name, expected) in [
        ("hack.BPS", text.get_patch_alone()),
        ("lives.TXT", text.get_cheats_alone()),
        ("hack.ips", text.get_patch_kind()),
        ("hack.XDELTA", text.get_patch_kind()),
        ("game.srm", text.get_save_alone()),
        ("game.EEP", text.get_save_alone()),
        ("", text.get_folder_alone()),
    ] {
        assert!(!desktop.open(&ui, games.join(name), None, GameOpen::CommandLine));
        assert_eq!(ui.get_screen().status, expected, "{name}");
        assert!(desktop.idle());
    }
    // A game that is listed has played, whatever its name. The worker looks
    // for it, because its drive may be gone.
    assert!(desktop.open(&ui, games.join("game.srm"), None, GameOpen::Listed));
    drop(desktop);
    until("the start fails", &|| app.borrow().idle());
    ui.hide().unwrap();
}

#[cfg(slint_inspection)]
#[test]
fn a_dropped_folder_becomes_the_games_folder_only_if_there_is_none() {
    use super::drop_site::drop_file;
    use super::setup::folder::tests::connect;
    use crate::LibraryAction;

    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let profile = root.path().join("profile");
    // A folder's name can look like a save, and a game's like a folder.
    let (games, other) = (root.path().join("games.sav"), root.path().join("other"));
    for folder in [&games, &other] {
        std::fs::create_dir(folder).unwrap();
        std::fs::write(folder.join("game.z64"), "not one").unwrap();
    }
    let (ui, app) = connect(&profile, false, None);
    let text = ui.global::<PlayerMessages>();
    let shown = || {
        let app = app.borrow();
        (
            app.library.showing(),
            app.library.folder().map(Path::to_owned),
        )
    };
    let back = || {
        ui.invoke_library_action(LibraryAction::Back, -1, SharedString::default());
        assert!(app.borrow().idle());
    };
    assert_eq!(shown(), (false, None));
    assert!(drop_file(&app, &ui, games.clone()));
    let ours = pinch64_player::settle(&profile, &games);
    assert_eq!(shown(), (true, Some(ours.clone())));
    // Not while its list is open.
    assert!(!drop_file(&app, &ui, other.clone()));
    back();
    assert!(!drop_file(&app, &ui, other));
    assert_eq!(ui.get_screen().status, text.get_other_folder());
    assert_eq!(shown(), (false, Some(ours.clone())));
    // The same one only opens its list.
    assert!(drop_file(&app, &ui, games.clone()));
    assert_eq!(ui.get_screen().status, "");
    assert_eq!(shown(), (true, Some(ours)));
    back();
    // A game is asked for as before, and a save is no game.
    assert!(drop_file(&app, &ui, games.join("game.z64")));
    let begun = std::time::Instant::now();
    while !app.borrow().idle() || ui.get_screen().status.is_empty() {
        assert!(begun.elapsed().as_secs() < 60);
        app.borrow_mut().observe(&ui, false);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(!drop_file(&app, &ui, root.path().join("game.fla")));
    assert_eq!(ui.get_screen().status, text.get_save_alone());
    app.borrow_mut().closing = true;
    Desktop::finish(app).unwrap();
}

#[test]
fn a_retry_before_the_first_redraw_does_not_inherit_the_startup_wait() {
    assert!(matches!(
        GameOpen::CommandLine.plan(true),
        (Launch::Play, true)
    ));
    assert!(matches!(GameOpen::Drop.plan(true), (Launch::Play, false)));
    for mode in [Launch::Play, Launch::Paused, Launch::Buffered] {
        let (launch, wait) = GameOpen::Picker(mode).plan(true);
        assert!(launch == mode && !wait);
    }
    assert!(matches!(
        GameOpen::CommandLine.plan(false),
        (Launch::Play, false)
    ));
}

#[test]
fn only_an_ordinary_launch_may_go_on_where_the_game_ended() {
    for source in [GameOpen::CommandLine, GameOpen::Drop, GameOpen::Listed] {
        assert!(source.as_chosen());
    }
    for source in [GameOpen::LeftOff([0; 32]), GameOpen::Beginning] {
        assert!(!source.as_chosen());
    }
    for (mode, may) in [
        (Launch::Play, true),
        (Launch::Patched, true),
        (Launch::Cheats, true),
        (Launch::CheatGame, true),
        (Launch::Paused, false),
        (Launch::Buffered, false),
        (Launch::HostRoom, false),
        (Launch::JoinRoom, false),
    ] {
        assert_eq!(GameOpen::Picker(mode).as_chosen(), may);
    }
}

// The Windows package runner has no Vulkan device.
#[cfg(slint_inspection)]
#[cfg_attr(windows, ignore = "requires a Windows Vulkan device")]
#[test]
fn games_go_on_where_they_ended_once_the_player_sets_that() {
    use super::setup::folder::tests::connect;
    use crate::guest;
    use pinch64_player::{Action, Problem, StateResult};
    i_slint_backend_testing::init_no_event_loop();
    let folder = tempfile::tempdir().unwrap();
    let (profile, game) = (folder.path().join("profile"), folder.path().join("a.z64"));
    let mut code = guest::vi_ntsc(0x10_0000);
    code.extend([0x1000_ffff, 0]);
    std::fs::write(&game, guest::rom(code)).unwrap();
    let (ui, app) = connect(&profile, false, None);
    let until = |done: &dyn Fn(&super::Desktop) -> bool| {
        let begun = std::time::Instant::now();
        while !done(&app.borrow()) {
            assert!(begun.elapsed().as_secs() < 60, "{:?}", ui.get_screen());
            app.borrow_mut().observe(&ui, false);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    let open = |source| {
        assert!(app.borrow_mut().open(&ui, game.clone(), None, source));
        until(&|app| app.view.phase != Phase::Home || app.view.problem != Problem::None);
        app.borrow().view.state_result
    };
    let pause = || {
        // Going on may have asked to play since the last look.
        app.borrow_mut().observe(&ui, false);
        until(&|app| app.view.pending == Pending::None);
        if app.borrow().view.phase == Phase::Playing {
            assert!(app.borrow_mut().player.request(Action::Pause));
            until(&|app| app.view.phase == Phase::Paused);
        }
    };
    let end = || {
        pause();
        let end = Action::Return {
            discard_programming: false,
        };
        assert!(app.borrow_mut().player.request(end));
        until(&|app| app.view.phase == Phase::Home);
    };

    open(GameOpen::Listed);
    if app.borrow().view.problem == Problem::NoGraphicsDriver && std::env::var_os("CI").is_none() {
        eprintln!("skipped: no Vulkan device");
        app.borrow_mut().closing = true;
        drop(super::Desktop::finish(app));
        return;
    }
    assert_eq!(app.borrow().view.problem, Problem::None);
    assert!(app.borrow_mut().player.request(Action::Pause));
    until(&|app| app.view.phase == Phase::Paused);
    assert!(app.borrow_mut().player.request(Action::CaptureState));
    until(&|app| app.view.state_result == StateResult::Captured);
    end();
    // A game that played for a minute keeps this itself.
    let state = std::fs::read_dir(profile.join("states"))
        .unwrap()
        .map(|file| file.unwrap().path())
        .find(|path| path.extension().is_some_and(|end| end == "state"))
        .unwrap();
    let name = format!("{}-end.state", state.file_stem().unwrap().display());
    std::fs::copy(&state, state.with_file_name(name)).unwrap();

    // Off, as it is for everyone at first.
    assert_eq!(open(GameOpen::Listed), StateResult::Idle);
    assert!(app.borrow_mut().player.request(Action::Pause));
    until(&|app| app.view.phase == Phase::Paused);
    // The pause menu's own test presses this row, on its page.
    let press = |row| {
        ui.invoke_request(crate::Intent::Starting);
        ui.invoke_request(row);
    };
    ui.invoke_request(crate::Intent::Starting);
    assert_eq!(ui.get_progress().focus, crate::Intent::Background);
    press(crate::Intent::ResumeGames);
    until(&|app| app.row_saving.is_none());
    assert!(ui.get_screen().resumes);
    end();

    assert_eq!(open(GameOpen::Listed), StateResult::Loaded);
    // The game's own choice comes first, and Home knows it.
    let choose = |choice| {
        pause();
        while ui.get_screen().game_start != choice {
            press(crate::Intent::GameStart);
            assert!(app.borrow().row_saving.is_some());
            until(&|app| app.row_saving.is_none());
        }
        end();
        until(&|app| app.recents.left_off(0).is_some() && !app.recents.looking_at_last());
        let row = slint::Model::row_data(&ui.get_recent_games(), 0).unwrap();
        assert_eq!(row.start, choice);
    };
    choose(crate::GameStart::Beginning);
    assert_eq!(open(GameOpen::Listed), StateResult::Idle);
    assert!(app.borrow_mut().player.request(Action::Pause));
    until(&|app| app.view.phase == Phase::Paused);
    press(crate::Intent::ResumeGames);
    until(&|app| app.row_saving.is_none());
    assert!(!ui.get_screen().resumes);
    end();
    assert_eq!(open(GameOpen::Listed), StateResult::Idle);
    choose(crate::GameStart::LeftOff);
    assert_eq!(open(GameOpen::Listed), StateResult::Loaded);
    choose(crate::GameStart::LikeOthers);
    assert_eq!(open(GameOpen::Listed), StateResult::Idle);
    assert!(app.borrow_mut().player.request(Action::Pause));
    until(&|app| app.view.phase == Phase::Paused);
    press(crate::Intent::ResumeGames);
    until(&|app| app.row_saving.is_none());
    choose(crate::GameStart::LeftOff);
    assert_eq!(open(GameOpen::Listed), StateResult::Loaded);
    choose(crate::GameStart::LikeOthers);
    assert_eq!(open(GameOpen::Beginning), StateResult::Idle);
    until(&|app| app.view.pending == Pending::None);
    assert!(app.borrow_mut().player.request(Action::Pause));
    until(&|app| app.view.phase == Phase::Paused);
    press(crate::Intent::ReopenLast);
    until(&|app| app.row_saving.is_none());
    assert!(ui.get_screen().reopens);
    end();
    app.borrow_mut().closing = true;
    drop(super::Desktop::finish(app));

    // The next starts do as they were told.
    let start = |asked: Option<&PathBuf>, done: &dyn Fn(&super::Desktop) -> bool| {
        let (ui, app) = connect(&profile, false, asked.cloned());
        let begun = std::time::Instant::now();
        while !done(&app.borrow()) {
            assert!(begun.elapsed().as_secs() < 60, "{:?}", ui.get_screen());
            ui.invoke_observe(false);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        (ui, app)
    };
    let close = |app: std::rc::Rc<std::cell::RefCell<super::Desktop>>| {
        app.borrow_mut().closing = true;
        super::Desktop::finish(app).unwrap();
    };
    let mark = profile.join("reopen.lock");
    let (_ui, app) = start(None, &|app| app.view.state_result == StateResult::Loaded);
    assert_eq!(std::fs::metadata(&mark).unwrap().len(), 1);
    // Another window leaves that game alone.
    let (_other_ui, other) = start(None, &|app| !app.reopen.waits());
    assert_eq!(other.borrow().view.pending, Pending::None);
    assert_eq!(other.borrow().message, "");
    close(other);
    // The window went without a close, such as when its display failed.
    super::Desktop::finish(app).unwrap();
    assert_eq!(std::fs::metadata(&mark).unwrap().len(), 1);
    std::fs::write(&mark, b"").unwrap();

    // The player can close it, so it works.
    let (ui, app) = start(None, &|app| app.view.state_result == StateResult::Loaded);
    app.borrow_mut().closing = true;
    while app.borrow().view.phase != Phase::Home || app.borrow().view.pending != Pending::None {
        ui.invoke_observe(false);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(std::fs::metadata(&mark).unwrap().len(), 0);
    close(app);

    // A process that stopped leaves this.
    std::fs::write(&mark, b"1").unwrap();
    let (_ui, app) = start(None, &|app| !app.reopen.waits());
    assert_eq!(app.borrow().view.pending, Pending::None);
    assert!(app.borrow().message.contains("didn’t open a.z64"));
    close(app);
    std::fs::write(&mark, b"").unwrap();

    // A game that was asked for comes first.
    let other = folder.path().join("b.z64");
    std::fs::copy(&game, &other).unwrap();
    let (ui, app) = start(Some(&other), &|app| app.view.phase != Phase::Home);
    assert_eq!(ui.get_game_name(), "b.z64");
    close(app);

    // Now that one is the last game. Gone, it leaves Home as it is.
    std::fs::remove_file(&other).unwrap();
    let (_ui, app) = start(None, &|app| !app.reopen.waits());
    assert_eq!(app.borrow().view.pending, Pending::None);
    close(app);
}

#[test]
fn a_fullscreen_start_waits_for_the_command_line_session() {
    use Phase::{Home, Interrupted, Paused, Playing};
    let run = |start: StartFullscreen, steps: &[(Phase, Pending)]| {
        let mut state = start;
        let entered: Vec<bool> = steps
            .iter()
            .map(|&(phase, pending)| state.observe(phase, pending))
            .collect();
        (entered, state)
    };
    // The open was accepted, but failed before its first observation, and
    // a dropped game follows.
    let mut state = StartFullscreen::Asked;
    state.accepted();
    assert!(!state.observe(Home, Pending::None));
    assert!(!state.observe(Home, Pending::Opening));
    assert!(!state.observe(Playing, Pending::None));
    let mut state = StartFullscreen::Off;
    state.accepted();
    assert_eq!(state, StartFullscreen::Off);
    let idle = (Home, Pending::None);
    let opening = (Home, Pending::Opening);
    let choosing = (Home, Pending::Choosing);
    // The session starts, through a ZIP choice, once.
    let (entered, state) = run(
        StartFullscreen::Asked,
        &[
            idle,
            opening,
            choosing,
            opening,
            (Playing, Pending::None),
            idle,
            opening,
            (Playing, Pending::None),
        ],
    );
    assert_eq!(
        entered,
        [false, false, false, false, true, false, false, false]
    );
    assert_eq!(state, StartFullscreen::Off);
    // A paused start enters too.
    assert_eq!(
        run(StartFullscreen::Asked, &[opening, (Paused, Pending::None)]).0,
        [false, true]
    );
    // A failed or cancelled open, or a game that stopped at once, leaves
    // the next game windowed.
    for first in [idle, (Interrupted, Pending::None)] {
        let (entered, state) = run(
            StartFullscreen::Asked,
            &[opening, first, opening, (Playing, Pending::None)],
        );
        assert!(entered.iter().all(|entered| !entered), "{first:?}");
        assert_eq!(state, StartFullscreen::Off);
    }
    // Without the option nothing changes.
    assert!(
        run(StartFullscreen::Off, &[opening, (Playing, Pending::None)])
            .0
            .iter()
            .all(|entered| !entered)
    );
}

#[cfg(slint_inspection)]
#[test]
fn cheats_are_chosen_from_their_file_before_the_game() {
    use i_slint_backend_testing::ElementHandle;
    use slint::Model;
    use slint::platform::{Key, WindowEvent};

    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let profile = root.path().join("profile");
    let file = root.path().join("cheats.cht");
    std::fs::write(
        &file,
        "cheats = 3\n\
         cheat0_desc = \"Lives\"\ncheat0_code = \"80001000 0063\"\n\
         cheat1_desc = \"Broken\"\ncheat1_code = \"12001000 0063\"\n\
         cheat2_desc = \"Health\"\ncheat2_code = \"80001001 0063\"\n",
    )
    .unwrap();
    let ui = AppWindow::new().unwrap();
    let startup = crate::startup::Startup {
        profile,
        brand: None,
        game: None,
        portable: false,
        exit_after_game: false,
        fullscreen: false,
        add_on: None,
    };
    let app = Desktop::connect(&ui, startup).unwrap();
    ui.window().set_size(slint::LogicalSize::new(640., 600.));
    ui.show().unwrap();
    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(320));
    let tap = |text: SharedString| {
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text });
        settle();
    };
    let row = |label: &str| {
        ElementHandle::find_by_accessible_label(&ui, label)
            .next()
            .unwrap_or_else(|| panic!("no {label}"))
    };
    // This backend has no native chooser, so stand in for its answer.
    let pick = |action, mode, answer| {
        let mut desktop = app.borrow_mut();
        let desktop = &mut *desktop;
        let begun = desktop
            .setup
            .begin_launch(&desktop.view, action, ui.get_setup().key);
        assert!(begun == Some(mode));
        desktop.finish_pick(&ui, mode, Ok(answer));
    };
    let listed = |file: &Path| {
        let cheats = pinch64_player::cheat_file(file, true).unwrap();
        Some(Selection::Cheats(file.to_owned(), cheats))
    };
    let on = || Some(app.borrow().setup.chosen_cheats()?.1);
    row("Game setup…").invoke_accessible_default_action();
    settle();
    pick(SetupAction::OpenCheats, Launch::Cheats, listed(&file));
    settle();
    // The file has them all off, so the first usable one has the focus.
    assert_eq!(row("Choose the game…").accessible_enabled(), Some(false));
    assert_eq!(row("Broken").accessible_enabled(), Some(false));
    let reason = row("Broken").accessible_description().unwrap();
    assert!(reason.contains("line 5"), "{reason}");
    tap(Key::Return.into());
    assert_eq!(on(), Some(vec!["Lives".to_owned()]));
    // The row stays in use while it changes, and the broken one comes last.
    tap(Key::Return.into());
    assert_eq!(on(), None);
    let last = ui.get_setup().cheats.row_data(2).unwrap();
    assert_eq!(last.name, "Broken");
    tap(Key::Tab.into());
    tap(Key::Return.into());
    assert_eq!(on(), Some(vec!["Health".to_owned()]));
    row("Health · On");
    assert_eq!(row("Choose the game…").accessible_enabled(), Some(true));
    // Cancelling the game's chooser keeps the choice.
    pick(SetupAction::CheatGame, Launch::CheatGame, None);
    settle();
    assert_eq!(on(), Some(vec!["Health".to_owned()]));
    row("Back").invoke_accessible_default_action();
    settle();
    assert_eq!(ui.get_setup().page, crate::SetupPage::Overview);
    // Nor does leaving the list lose it, though no game has started.
    pick(SetupAction::OpenCheats, Launch::Cheats, listed(&file));
    settle();
    assert_eq!(on(), Some(vec!["Health".to_owned()]));
    row("Back").invoke_accessible_default_action();
    settle();

    // What was played from another file returns, with the focus on the next step.
    let text = std::fs::read(&file).unwrap();
    let file = root.path().join("other.cht");
    std::fs::write(&file, text).unwrap();
    let game = root.path().join("game.z64");
    let played = Played {
        member: None,
        transfers: Default::default(),
        path: game.clone(),
        digest: None,
        patched: None,
        add_on: Some(AddOn::Cheats {
            file: file.clone(),
            on: Some(vec!["Broken".into(), "Health".into()]),
            patch: None,
        }),
    };
    app.borrow_mut().recents.remember(played);
    pick(SetupAction::OpenCheats, Launch::Cheats, listed(&file));
    settle();
    assert_eq!(on(), Some(vec!["Health".to_owned()]));
    assert_eq!(ui.get_setup().focus, SetupAction::CheatGame);
    row("Back").invoke_accessible_default_action();
    settle();

    // Once the file is corrected, the broken one is on as it was played.
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.replace("12001000", "80001002")).unwrap();
    pick(SetupAction::OpenCheats, Launch::Cheats, listed(&file));
    settle();
    let both = vec!["Broken".to_owned(), "Health".to_owned()];
    assert_eq!(on(), Some(both));
    row("Back").invoke_accessible_default_action();
    settle();

    // A long file shows its first cheats, and a search finds the others.
    let long: String = (0..200)
        .map(|n| format!("cheat{n}_desc = \"Item {n}\"\ncheat{n}_code = \"80001000 0001\"\n"))
        .collect();
    std::fs::write(&file, format!("cheats = 200\n{long}")).unwrap();
    pick(SetupAction::OpenCheats, Launch::Cheats, listed(&file));
    settle();
    let search = |text: &str| {
        row("Search cheats").set_accessible_value(text);
        settle();
    };
    let found = || {
        (
            ui.get_setup().cheats_found,
            ui.get_setup().cheats.row_count(),
        )
    };
    assert_eq!(found(), (200, 50));
    tap(Key::Backtab.into());
    search("ITEM 19");
    assert_eq!(found(), (12, 12));
    row("12 cheats found");
    // Down in the field goes to the first result, which takes its own press.
    tap(Key::DownArrow.into());
    assert_eq!(on(), None);
    tap(Key::Return.into());
    assert_eq!(on(), Some(vec!["Item 19".to_owned()]));
    // Escape there returns to the search, empty, and there it does the same.
    tap(Key::Escape.into());
    assert_eq!(found(), (200, 50));
    assert_eq!(row("Search cheats").accessible_value().unwrap(), "");
    tap("1".into());
    assert_eq!(row("Search cheats").accessible_value().unwrap(), "1");
    tap(Key::Escape.into());
    assert_eq!(found(), (200, 50));
    assert_eq!(on(), Some(vec!["Item 19".to_owned()]));
    // It stays on when a search leaves it out, and comes first after that.
    search("199");
    assert_eq!(found(), (1, 1));
    assert_eq!(on(), Some(vec!["Item 19".to_owned()]));
    search("nothing");
    assert_eq!(found(), (0, 0));
    row("No cheats match your search.");
    search("");
    row("Item 19 · On");
    assert_eq!(found(), (200, 50));
    row("Back").invoke_accessible_default_action();
    settle();

    // A file that can't be used returns to Home with the reason.
    let answer = Some(Selection::Unusable(Problem::ReadCheats));
    pick(SetupAction::OpenCheats, Launch::Cheats, answer);
    settle();
    assert_eq!(ui.get_setup().page, crate::SetupPage::Closed);
    let reason = ui.global::<PlayerMessages>().get_read_cheats();
    assert_eq!(app.borrow().message, reason);

    // A launcher gets the choice last played with the game, and no other.
    let patch = || Some(root.path().join("new.bps"));
    for (game, patch, on) in [
        (&game, None, Some(vec!["Broken".into(), "Health".into()])),
        (&game, patch(), None),
        (&root.path().join("new.z64"), None, None),
    ] {
        let cheats = |on| {
            Some(AddOn::Cheats {
                file: file.clone(),
                on,
                patch: patch.clone(),
            })
        };
        let mut add_on = cheats(None);
        app.borrow().last_cheats(game, &mut add_on);
        assert_eq!(add_on, cheats(on));
    }
    Desktop::finish(app).unwrap();
    ui.hide().unwrap();
}

#[cfg(all(unix, slint_inspection))]
#[test]
fn a_portable_player_knows_files_that_are_chosen_under_a_link() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let [real, link] = ["disk/app", "link/app"].map(|app| root.path().join(app));
    std::fs::create_dir_all(&real).unwrap();
    std::os::unix::fs::symlink(root.path().join("disk"), root.path().join("link")).unwrap();
    let ui = AppWindow::new().unwrap();
    let startup = crate::startup::Startup {
        profile: real.join(pinch64_player::PORTABLE_PROFILE),
        brand: None,
        game: None,
        portable: true,
        exit_after_game: false,
        fullscreen: false,
        add_on: None,
    };
    let app = Desktop::connect(&ui, startup).unwrap();
    let cheats = |app: &Path, on| AddOn::Cheats {
        file: app.join("c.txt"),
        on,
        patch: None,
    };
    let on = Some(vec!["Health".to_owned()]);
    let played = |app: &Path| Played {
        member: None,
        transfers: Default::default(),
        path: app.join("a.z64"),
        digest: None,
        patched: None,
        add_on: Some(cheats(app, on.clone())),
    };
    let ask = |source, on| {
        let add_on = Some(cheats(&link, on));
        app.borrow().asked(link.join("a.z64"), add_on, &source)
    };
    // A launcher uses the link each time and gets the last choice.
    app.borrow_mut().recents.remember(played(&real));
    assert_eq!(ask(GameOpen::CommandLine, None), played(&real));
    // An adopted list can have the link. Its entry stays the same one.
    assert_eq!(ask(GameOpen::Listed, on.clone()), played(&link));
    Desktop::finish(app).unwrap();
}

#[cfg(slint_inspection)]
#[test]
fn recent_and_continue_reject_a_missing_cartridge_before_rendering() {
    use super::setup::folder::tests::connect;
    use pinch64_player::{Recent, recent::Transfer};
    use sha2::Digest;
    i_slint_backend_testing::init_no_event_loop();
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("profile");
    let game = directory.path().join("game.z64");
    std::fs::write(&game, crate::guest::rom(vec![0x1000_ffff, 0])).unwrap();
    let mut row = Played::new(game.clone(), None);
    let cart = directory.path().join("missing.gb");
    row.transfers = std::sync::Arc::new([
        Some(Transfer::Cartridge {
            path: cart.clone(),
            digest: [9; 32],
            clock: false,
        }),
        None,
        None,
        None,
    ]);
    row.digest = Some(sha2::Sha256::digest(std::fs::read(&game).unwrap()).into());
    Recent::add(&profile, &row).unwrap();
    let (ui, app) = connect(&profile, false, None);
    for (source, expected) in [
        (GameOpen::Listed, Problem::MissingGameBoy),
        (GameOpen::LeftOff([1; 32]), Problem::ChangedGameBoy),
    ] {
        assert!(app.borrow_mut().open(&ui, game.clone(), None, source));
        let start = std::time::Instant::now();
        loop {
            app.borrow_mut().observe(&ui, false);
            if app.borrow().view.pending == Pending::None {
                break;
            }
            assert!(start.elapsed().as_secs() < 30);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let state = app.borrow();
        assert_eq!(state.view.phase, Phase::Home);
        assert_eq!(state.view.problem, expected);
        assert_eq!(state.recents.games(), [row.clone()]);
        std::fs::write(&cart, vec![0; 0x8000]).unwrap();
    }
    Desktop::finish(app).unwrap();
}
