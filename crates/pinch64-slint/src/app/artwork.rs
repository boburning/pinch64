// SPDX-License-Identifier: GPL-3.0-or-later

//! The picture of the selected game in the games folder panel. Files are
//! read and written on a thread that nothing joins, one at a time. A result
//! is shown only for the game it belongs to.

use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};

use pinch64_player::artwork::{self, Artwork, ArtworkError};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

type Game = [u8; 32];
type Outcome = Result<Option<Artwork>, ArtworkError>;

struct Job {
    game: Game,
    adding: bool,
    /// The kept copy changed since, so what this read is out of date.
    stale: bool,
    outcome: mpsc::Receiver<Outcome>,
}

pub(super) struct Pictures {
    profile: PathBuf,
    wake: Arc<dyn Fn() + Send + Sync>,
    job: Option<Job>,
    /// A picture chosen while a job ran.
    next: Option<(Game, PathBuf)>,
    wanted: Option<Game>,
    /// What is known of one game's picture. None once it has none.
    known: Option<(Game, Option<Image>)>,
}

fn image(artwork: &Artwork) -> Image {
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
        &artwork.rgba,
        artwork.width,
        artwork.height,
    ))
}

impl Pictures {
    pub(super) fn new(profile: &Path, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            profile: profile.to_owned(),
            wake,
            job: None,
            next: None,
            wanted: None,
            known: None,
        }
    }

    /// Show the picture of this game, once it is read.
    pub(super) fn want(&mut self, game: Option<Game>) {
        self.wanted = game;
        self.start();
    }

    /// The picture of the wanted game, if it has one and that is known.
    pub(super) fn image(&self) -> Option<&Image> {
        let (game, image) = self.known.as_ref()?;
        image.as_ref().filter(|_| self.wanted == Some(*game))
    }

    /// Whether a chosen picture is still being read or stored.
    pub(super) fn adding(&self) -> bool {
        self.next.is_some() || self.job.as_ref().is_some_and(|job| job.adding)
    }

    pub(super) fn add(&mut self, game: Game, source: PathBuf) {
        self.next = Some((game, source));
        self.start();
    }

    pub(super) fn remove(&mut self, game: Game) -> bool {
        if artwork::remove(&self.profile, &game).is_err() {
            return false;
        }
        if let Some(job) = &mut self.job {
            job.stale |= !job.adding && job.game == game;
        }
        self.known = Some((game, None));
        true
    }

    fn start(&mut self) {
        if self.job.is_some() {
            return;
        }
        let (game, source) = match self.next.take() {
            Some((game, source)) => (game, Some(source)),
            None => match self.wanted {
                Some(game) if self.known.as_ref().is_none_or(|(known, _)| *known != game) => {
                    (game, None)
                }
                _ => return,
            },
        };
        let (send, outcome) = mpsc::channel();
        let (profile, wake) = (self.profile.clone(), self.wake.clone());
        let adding = source.is_some();
        let started = std::thread::Builder::new()
            .name("game picture".into())
            .spawn(move || {
                let result = match source {
                    Some(source) => artwork::add(&profile, &game, &source).map(Some),
                    // A damaged copy counts as none, and can be replaced.
                    None => Ok(artwork::load(&profile, &game).unwrap_or_default()),
                };
                // The player may have closed since.
                if send.send(result).is_ok() {
                    wake();
                }
            });
        // Without a thread the sender is gone, which ends the job below.
        let _ = started;
        self.job = Some(Job {
            game,
            adding,
            stale: false,
            outcome,
        });
    }

    /// Take a result. An error is that of a picture that was not added.
    pub(super) fn observe(&mut self) -> Result<(), ArtworkError> {
        let Some(job) = &self.job else { return Ok(()) };
        let outcome = match job.outcome.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return Ok(()),
            Ok(outcome) => outcome,
            Err(mpsc::TryRecvError::Disconnected) if job.adding => Err(ArtworkError::Source),
            Err(mpsc::TryRecvError::Disconnected) => Ok(None),
        };
        let job = self.job.take().expect("checked above");
        let result = match outcome {
            Ok(artwork) if !job.stale => {
                self.known = Some((job.game, artwork.as_ref().map(image)));
                Ok(())
            }
            Ok(_) => Ok(()),
            Err(error) => Err(error),
        };
        self.start();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    pub(in crate::app) const PNG: &[u8] = include_bytes!("../../ui/brand/pinch64-256.png");

    fn settle(pictures: &mut Pictures) -> Result<(), ArtworkError> {
        for _ in 0..2000 {
            pictures.observe()?;
            if pictures.job.is_none() {
                return Ok(());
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
        pictures.want(Some([1; 32]));
        pictures.add([1; 32], source.clone());
        assert!(pictures.adding());
        // The selection moves on before the picture is stored.
        pictures.want(Some([2; 32]));
        settle(&mut pictures).unwrap();
        assert!(!pictures.adding() && pictures.image().is_none());
        pictures.want(Some([1; 32]));
        assert!(pictures.image().is_none(), "not read yet");
        settle(&mut pictures).unwrap();
        assert_eq!(pictures.image().unwrap().size().width, 256);
        pictures.want(None);
        assert!(pictures.image().is_none());
    }

    #[test]
    fn a_removed_picture_does_not_come_back_from_an_older_read() {
        let (_directory, source, mut pictures) = start();
        pictures.want(Some([1; 32]));
        pictures.add([1; 32], source);
        settle(&mut pictures).unwrap();
        // Read it again, and remove it before that has an answer.
        pictures.known = None;
        pictures.want(Some([1; 32]));
        assert!(pictures.job.is_some());
        assert!(pictures.remove([1; 32]));
        settle(&mut pictures).unwrap();
        assert!(pictures.image().is_none());
    }

    #[test]
    fn a_picture_that_can_not_be_read_keeps_the_last_one() {
        let (directory, source, mut pictures) = start();
        pictures.want(Some([1; 32]));
        pictures.add([1; 32], source);
        settle(&mut pictures).unwrap();
        pictures.add([1; 32], directory.path().join("gone.png"));
        assert!(matches!(settle(&mut pictures), Err(ArtworkError::Source)));
        assert!(!pictures.adding() && pictures.image().is_some());
    }
}
