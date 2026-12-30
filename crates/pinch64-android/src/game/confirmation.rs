// SPDX-License-Identifier: GPL-3.0-or-later

use super::{End, Game};

pub(super) enum Wake {
    Resume,
    Button(u16, bool),
    Timeout,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Decision {
    Pending,
    Resume,
    Close(End),
}

pub(super) struct Confirmation {
    requested: End,
    returned: bool,
}

impl Confirmation {
    pub(super) fn new(requested: End) -> Self {
        Self {
            requested,
            returned: false,
        }
    }

    // The activity publishes a decision separately from the Slint focus
    // event. Check on return and on each foreground button, even if there
    // is never a quiet interval for the fallback timeout.
    pub(super) fn poll(
        &mut self,
        game: &mut Game,
        wake: Wake,
        reply: Option<i32>,
    ) -> Result<Decision, String> {
        self.returned |= matches!(wake, Wake::Resume);
        let close = match reply {
            Some(0) => return Ok(Decision::Pending),
            Some(1) => true,
            Some(-1) => false,
            _ => return Err("Could not confirm. Retry End game.".into()),
        };
        #[cfg(target_os = "android")]
        let _decision = super::android::trace("Pinch64.decision");
        game.recheck_end(self.requested, close)?;
        if close {
            return Ok(Decision::Close(self.requested));
        }
        // Never replay a button queued before the dialog took focus or
        // remember one while waiting for the user's answer.
        if self.returned
            && let Wake::Button(mask, down) = wake
        {
            game.button(mask, down);
        }
        Ok(Decision::Resume)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::guest;
    use std::fs;

    const B: u16 = 0x4000;

    fn at_prompt() -> (tempfile::TempDir, Game, Confirmation) {
        let dir = tempfile::tempdir().unwrap();
        let rom = guest::probe::probe_with_prefix(guest::count_sram(0xc00), true, false, 0);
        let mut game = Game::open(dir.path(), rom).unwrap();
        for _ in 0..32 {
            game.run().unwrap();
            if game.session.machine().last_cartridge_poll(0).is_some() {
                let requested = game.prepare_end().unwrap();
                assert_eq!(requested, End::Ready);
                game.pause();
                return (dir, game, Confirmation::new(requested));
            }
        }
        panic!("guest did not poll");
    }

    #[test]
    fn a_ready_decision_does_not_need_a_quiet_interval() {
        for (reply, expected) in [(-1, Decision::Resume), (1, Decision::Close(End::Ready))] {
            let (_dir, mut game, mut dialog) = at_prompt();
            let before = game.ticks();
            assert_eq!(
                dialog.poll(&mut game, Wake::Resume, Some(reply)),
                Ok(expected)
            );
            assert_eq!(game.ticks(), before);
        }
    }

    #[test]
    fn tap_after_cancel_reaches_the_next_field_and_releases_on_the_following_field() {
        let (_dir, mut game, mut dialog) = at_prompt();
        let before = game.ticks();
        assert_eq!(
            dialog.poll(&mut game, Wake::Resume, Some(0)),
            Ok(Decision::Pending)
        );
        assert_eq!(
            dialog.poll(&mut game, Wake::Button(B, true), Some(-1)),
            Ok(Decision::Resume)
        );
        game.button(B, false);
        assert_eq!(game.ticks(), before);
        for expected in [0x40, 0] {
            let start = game.ticks();
            assert!(game.run().unwrap().0);
            let polls = game.session.machine().cartridge_polls(0).unwrap();
            assert!(polls.count > 1);
            assert!(start <= polls.first.0.ticks());
            assert!(polls.first.0 < polls.last.0);
            assert_eq!(polls.first.1, [expected, 0, 0, 0]);
            assert_eq!(polls.last.1, [expected, 0, 0, 0]);
        }
    }

    #[test]
    fn pending_buttons_and_a_confirmed_close_do_not_press_anything() {
        let (_dir, mut game, mut dialog) = at_prompt();
        let before = game.ticks();
        assert_eq!(
            dialog.poll(&mut game, Wake::Resume, Some(0)),
            Ok(Decision::Pending)
        );
        for _ in 0..16 {
            assert_eq!(
                dialog.poll(&mut game, Wake::Button(B, true), Some(0)),
                Ok(Decision::Pending)
            );
        }
        assert_eq!(
            dialog.poll(&mut game, Wake::Button(B, true), Some(1)),
            Ok(Decision::Close(End::Ready))
        );
        assert_eq!((game.held, game.pressed, game.ticks()), (0, 0, before));
    }

    #[test]
    fn a_button_needs_focus_return_and_a_successful_recheck() {
        let (dir, mut game, mut dialog) = at_prompt();
        let before = game.ticks();
        assert_eq!(
            dialog.poll(&mut game, Wake::Button(B, true), Some(-1)),
            Ok(Decision::Resume)
        );
        assert_eq!((game.held, game.pressed), (0, 0));
        let mut dialog = Confirmation::new(game.prepare_end().unwrap());
        assert_eq!(
            dialog.poll(&mut game, Wake::Resume, Some(0)),
            Ok(Decision::Pending)
        );
        let save = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.extension().is_some_and(|ext| ext == "sav"))
            .unwrap();
        fs::write(save, b"new owner").unwrap();
        assert!(
            dialog
                .poll(&mut game, Wake::Button(B, true), Some(-1))
                .is_err()
        );
        assert_eq!((game.held, game.pressed, game.ticks()), (0, 0, before));
    }

    #[test]
    fn timeout_still_handles_a_dialog_without_a_focus_change() {
        let (_dir, mut game, mut dialog) = at_prompt();
        assert_eq!(
            dialog.poll(&mut game, Wake::Timeout, Some(0)),
            Ok(Decision::Pending)
        );
        assert_eq!(
            dialog.poll(&mut game, Wake::Timeout, Some(-1)),
            Ok(Decision::Resume)
        );
        assert!(dialog.poll(&mut game, Wake::Timeout, None).is_err());
    }
}
