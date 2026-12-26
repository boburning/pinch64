// SPDX-License-Identifier: GPL-3.0-or-later

//! The picture of the selected game in the games folder panel. Files are
//! read and written on threads that nothing joins, because a chosen file
//! can sit on a drive that does not answer. A result is used only for the
//! game it belongs to.

use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};

use pinch64_player::StatePicture;
use pinch64_player::artwork::{self, Artwork, ArtworkError};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

use crate::PictureState;

pub(super) type Game = [u8; 32];
pub(super) type Wake = Arc<dyn Fn() + Send + Sync>;

/// Pictures that may be added at once, one for each game.
const ADDING: usize = 4;

/// What to look for, by the images that each picture belongs to.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Look {
    /// The game that the player's own picture is for.
    pub(super) own: Option<Game>,
    /// The game as it was played, after any patch.
    pub(super) played: Option<Game>,
    pub(super) cheats: bool,
}

impl From<Game> for Look {
    fn from(game: Game) -> Self {
        Self {
            own: Some(game),
            played: Some(game),
            cheats: false,
        }
    }
}

/// One answer from a thread. A thread that failed gives none.
pub(super) struct Job<K, T> {
    game: K,
    answer: mpsc::Receiver<T>,
}

impl<K, T: Send + 'static> Job<K, T> {
    pub(super) fn start(game: K, wake: Wake, work: impl FnOnce() -> T + Send + 'static) -> Self {
        /// Wakes also when a decoder panics.
        struct Last(Wake);
        impl Drop for Last {
            fn drop(&mut self) {
                (self.0)();
            }
        }
        let (send, answer) = mpsc::channel();
        // Without a thread the sender is gone, which ends the job.
        let _ = std::thread::Builder::new()
            .name("game picture".into())
            .spawn(move || {
                let _last = Last(wake);
                let send = send;
                let _ = send.send(work());
            });
        Self { game, answer }
    }

    /// None while it runs, then its answer if it has one.
    pub(super) fn ended(&self) -> Option<Option<T>> {
        match self.answer.try_recv() {
            Ok(answer) => Some(Some(answer)),
            Err(mpsc::TryRecvError::Disconnected) => Some(None),
            Err(mpsc::TryRecvError::Empty) => None,
        }
    }
}

pub(super) struct Pictures {
    profile: PathBuf,
    wake: Wake,
    /// One read of a kept copy at a time. The profile answers quickly.
    load: Option<Job<Look, Option<Found>>>,
    adds: Vec<Job<Game, Result<Artwork, ArtworkError>>>,
    wanted: Option<Look>,
    /// The answer for the current selection. Some(None) means we know
    /// the game has no picture. None means we haven't heard back yet.
    known: Option<Option<(Image, PictureState)>>,
    /// Whether a picture was added since that was asked last.
    added: bool,
}

/// What a game has to show.
enum Found {
    /// The picture that the player added.
    Added(Artwork),
    /// The game where it ended last.
    LeftOff(StatePicture),
}

/// The player's own picture comes first. A damaged copy counts as none, and
/// can be replaced.
fn find(profile: &Path, look: &Look) -> Option<Found> {
    let own = look.own.as_ref();
    let added = own.and_then(|game| artwork::load(profile, game).unwrap_or_default());
    added.map(Found::Added).or_else(|| {
        pinch64_player::left_off_picture(profile, look.played.as_ref()?, look.cheats)
            .map(Found::LeftOff)
    })
}

fn image(rgba: &[u8], width: u32, height: u32) -> Image {
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
        rgba, width, height,
    ))
}

impl Pictures {
    pub(super) fn new(profile: &Path, wake: Wake) -> Self {
        Self {
            profile: profile.to_owned(),
            wake,
            load: None,
            adds: Vec::new(),
            wanted: None,
            known: None,
            added: false,
        }
    }

    /// Read the picture again, because its file changed.
    pub(super) fn refresh(&mut self) {
        self.load = None;
        self.known = None;
    }

    /// True once after pictures were added.
    pub(super) fn take_added(&mut self) -> bool {
        std::mem::take(&mut self.added)
    }

    /// Show the picture of this game, once it is read.
    pub(super) fn want(&mut self, game: Option<Look>) {
        // Forget the previous answer on selection. A quick return needs
        // a fresh read even if the other game's read hasn't ended yet.
        if self.wanted != game {
            self.wanted = game;
            self.known = None;
        }
        if let Some(game) = game
            && self.load.is_none()
            && self.known.is_none()
        {
            let profile = self.profile.clone();
            self.load = Some(Job::start(game, self.wake.clone(), move || {
                find(&profile, &game)
            }));
        }
    }

    /// The picture of the wanted game, if it has one and that is known.
    pub(super) fn image(&self) -> Option<&Image> {
        let (image, _) = self.known.as_ref()?.as_ref()?;
        Some(image)
    }

    pub(super) fn state(&self) -> PictureState {
        match (self.wanted, &self.known) {
            (None, _) => PictureState::None,
            (Some(look), _) if self.adds.iter().any(|add| Some(add.game) == look.own) => {
                PictureState::Adding
            }
            (_, Some(Some((_, state)))) => *state,
            (_, Some(None)) => PictureState::None,
            (_, None) => PictureState::Loading,
        }
    }

    /// Room for another picture. Those under way can wait for their drives.
    pub(super) fn can_add(&self) -> bool {
        self.adds.len() < ADDING
    }

    pub(super) fn add(&mut self, game: Game, source: PathBuf) {
        if !self.can_add() || self.adds.iter().any(|add| add.game == game) {
            return;
        }
        let profile = self.profile.clone();
        self.adds.push(Job::start(game, self.wake.clone(), move || {
            artwork::add(&profile, &game, &source)
        }));
    }

    pub(super) fn remove(&mut self, game: Game) -> bool {
        let removed = artwork::remove(&self.profile, &game).is_ok();
        if removed {
            // A small file of the profile, like the one just removed.
            let look = game.into();
            self.learn(look, find(&self.profile, &look).as_ref());
        }
        removed
    }

    /// A read ends with its answer or a newer write for the same game.
    /// A late answer for another game must not displace the picture we
    /// returned to, or the fact that we just removed it.
    fn learn(&mut self, game: Look, found: Option<&Found>) {
        self.load.take_if(|load| load.game == game);
        if self.wanted == Some(game) {
            self.known = Some(found.map(|found| match found {
                Found::Added(artwork) => (
                    image(&artwork.rgba, artwork.width, artwork.height),
                    PictureState::Shown,
                ),
                Found::LeftOff(picture) => {
                    let (width, height) = picture.size();
                    (image(picture.rgba(), width, height), PictureState::LeftOff)
                }
            }));
        }
    }

    /// Take the answers. Returns the games whose picture was not added.
    pub(super) fn observe(&mut self) -> Vec<(Game, ArtworkError)> {
        if let Some(load) = &self.load
            && let Some(answer) = load.ended()
        {
            self.learn(load.game, answer.flatten().as_ref());
        }
        let mut failed = Vec::new();
        let mut index = 0;
        while let Some(add) = self.adds.get(index) {
            let game = add.game;
            let Some(answer) = add.ended() else {
                index += 1;
                continue;
            };
            self.adds.remove(index);
            match answer.unwrap_or(Err(ArtworkError::Source)) {
                Ok(artwork) => {
                    self.added = true;
                    self.learn(game.into(), Some(&Found::Added(artwork)));
                }
                Err(error) => failed.push((game, error)),
            }
        }
        failed
    }
}

/// End a game as the player does: a state, whose head is enough here, and
/// the picture made for it.
#[cfg(test)]
pub(crate) fn leave_off(profile: &Path, game: &Game) {
    let states = profile.join("states");
    std::fs::create_dir_all(&states).unwrap();
    let name: String = game.iter().map(|byte| format!("{byte:02x}")).collect();
    let digest = [b'a'; 64];
    let state = [&b"P64QST\x01"[..], &digest].concat();
    std::fs::write(states.join(format!("{name}-end.state")), state).unwrap();
    let mut picture = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(320, 240)
        .write_to(&mut picture, image::ImageFormat::Png)
        .unwrap();
    let picture = [&picture.into_inner()[..], &digest].concat();
    std::fs::write(states.join(format!("{name}-end.png")), picture).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const PNG: &[u8] = include_bytes!("../../ui/brand/pinch64-256.png");
    const A: Game = [1; 32];
    const B: Game = [2; 32];

    /// Until nothing runs. Returns the failures.
    fn settle(pictures: &mut Pictures) -> Vec<(Game, ArtworkError)> {
        let mut failed = Vec::new();
        for _ in 0..2000 {
            failed.extend(pictures.observe());
            pictures.want(pictures.wanted);
            if pictures.load.is_none() && pictures.adds.is_empty() {
                return failed;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the picture never came");
    }

    fn start() -> (tempfile::TempDir, PathBuf, Pictures) {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("box.png");
        std::fs::write(&source, PNG).unwrap();
        let pictures = Pictures::new(&directory.path().join("profile"), Arc::new(|| {}));
        (directory, source, pictures)
    }

    #[test]
    fn a_late_picture_belongs_to_its_own_game() {
        let (_directory, source, mut pictures) = start();
        pictures.want(Some(A.into()));
        assert_eq!(pictures.state(), PictureState::Loading);
        assert!(settle(&mut pictures).is_empty());
        assert_eq!(pictures.state(), PictureState::None);
        pictures.add(A, source);
        assert_eq!(pictures.state(), PictureState::Adding);
        // The selection moves on before the picture is stored.
        pictures.want(Some(B.into()));
        assert!(settle(&mut pictures).is_empty());
        assert_eq!(pictures.state(), PictureState::None);
        assert!(pictures.image().is_none());
        pictures.want(Some(A.into()));
        assert_eq!(pictures.state(), PictureState::Loading);
        assert!(settle(&mut pictures).is_empty());
        assert_eq!(pictures.state(), PictureState::Shown);
        assert_eq!(pictures.image().unwrap().size().width, 256);
        pictures.want(None);
        assert!(pictures.image().is_none());
    }

    #[test]
    fn a_quick_return_reads_the_selected_picture_again() {
        let (_directory, source, mut pictures) = start();
        pictures.want(Some(A.into()));
        assert!(settle(&mut pictures).is_empty());
        assert_eq!(pictures.state(), PictureState::None);

        // A copy appeared since we last read A. B has not answered yet.
        artwork::add(&pictures.profile, &A, &source).unwrap();
        pictures.want(Some(B.into()));
        pictures.want(Some(A.into()));
        assert_eq!(pictures.state(), PictureState::Loading);
        assert!(settle(&mut pictures).is_empty());
        assert_eq!(pictures.state(), PictureState::Shown);

        pictures.want(Some(B.into()));
        pictures.want(Some(A.into()));
        assert_eq!(pictures.state(), PictureState::Loading);
        assert!(pictures.image().is_none());
        assert!(settle(&mut pictures).is_empty());
        assert_eq!(pictures.state(), PictureState::Shown);
    }

    #[test]
    fn a_picture_of_the_players_own_covers_where_the_game_ended() {
        let (_directory, source, mut pictures) = start();
        let width = |pictures: &Pictures| pictures.image().unwrap().size().width;
        leave_off(&pictures.profile, &A);
        pictures.want(Some(A.into()));
        assert!(settle(&mut pictures).is_empty());
        assert_eq!(pictures.state(), PictureState::LeftOff);
        assert_eq!(width(&pictures), 320);
        pictures.add(A, source);
        assert!(settle(&mut pictures).is_empty());
        assert_eq!(pictures.state(), PictureState::Shown);
        assert_eq!(width(&pictures), 256);
        assert!(pictures.remove(A));
        assert_eq!(pictures.state(), PictureState::LeftOff);
        assert_eq!(width(&pictures), 320);
        pictures.want(Some(B.into()));
        assert!(settle(&mut pictures).is_empty());
        assert_eq!(pictures.state(), PictureState::None);
    }

    #[test]
    fn a_late_read_keeps_the_selected_games_picture_state() {
        let (_directory, source, mut pictures) = start();
        let saved = Found::Added(artwork::add(&pictures.profile, &A, &source).unwrap());
        let (wake, ready) = mpsc::channel();
        pictures.wake = Arc::new(move || {
            let _ = wake.send(());
        });
        for expected in [PictureState::Shown, PictureState::None] {
            // A's write finishes while B's read is still outstanding.
            pictures.want(Some(B.into()));
            pictures.want(Some(A.into()));
            pictures.learn(A.into(), Some(&saved));
            assert_eq!(pictures.state(), PictureState::Shown);
            if expected == PictureState::None {
                assert!(pictures.remove(A));
            }
            ready.recv_timeout(Duration::from_secs(10)).unwrap();
            assert!(pictures.observe().is_empty());
            pictures.want(Some(A.into()));
            assert_eq!(pictures.state(), expected);
            assert!(pictures.load.is_none());
        }
    }

    #[test]
    fn a_file_that_never_answers_holds_up_only_its_own_game() {
        let (_directory, source, mut pictures) = start();
        pictures.add(B, source.clone());
        assert!(settle(&mut pictures).is_empty());
        let mut stuck = Vec::new();
        for game in 3..3 + ADDING as u8 {
            assert!(pictures.can_add());
            let (answer, held) = mpsc::channel::<()>();
            stuck.push(answer);
            pictures
                .adds
                .push(Job::start([game; 32], Arc::new(|| {}), move || {
                    let _ = held.recv();
                    Err(ArtworkError::Source)
                }));
        }
        assert!(!pictures.can_add());
        pictures.want(Some(B.into()));
        for _ in 0..2000 {
            assert!(pictures.observe().is_empty());
            if pictures.state() == PictureState::Shown {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(pictures.state(), PictureState::Shown);
        pictures.want(Some([3; 32].into()));
        assert_eq!(pictures.state(), PictureState::Adding);
        drop(stuck);
        assert_eq!(settle(&mut pictures).len(), ADDING);
        assert!(pictures.can_add());
    }

    #[test]
    fn a_removed_picture_does_not_come_back_from_an_older_read() {
        let (_directory, source, mut pictures) = start();
        pictures.want(Some(A.into()));
        pictures.add(A, source);
        assert!(settle(&mut pictures).is_empty());
        // Read it again, and remove it before that has an answer.
        pictures.known = None;
        pictures.want(Some(A.into()));
        assert!(pictures.load.is_some());
        assert!(pictures.remove(A));
        assert!(settle(&mut pictures).is_empty());
        assert_eq!(pictures.state(), PictureState::None);
    }

    #[test]
    fn a_picture_that_can_not_be_read_keeps_the_last_one() {
        let (directory, source, mut pictures) = start();
        pictures.want(Some(A.into()));
        pictures.add(A, source);
        assert!(settle(&mut pictures).is_empty());
        pictures.add(A, directory.path().join("gone.png"));
        assert!(matches!(
            settle(&mut pictures)[..],
            [(A, ArtworkError::Source)]
        ));
        assert_eq!(pictures.state(), PictureState::Shown);
    }
}
