// SPDX-License-Identifier: GPL-3.0-or-later

//! Research only: play one game through the player service without a window.
//! `PINCH64_ROUTE` gives the controller input and `PINCH64_STEP_LOG` the
//! log. The schedule has one line for each action, in order: the guest time
//! from which it is due, in ticks, and what to do.
//!
//! ```text
//! cargo build --release -p pinch64-player --features hybrid --example play_script
//! play_script GAME PROFILE SCHEDULE [expansion] [pak] [card=FILE]
//! ```

use std::{
    path::{Path, PathBuf},
    thread::sleep,
    time::{Duration, Instant},
};

use pinch64_player::{
    Action, CardInstall, Observation, PakChoice, PakPreference, Pending, Phase, Player, Presence,
    Problem, SpeedSettings, StateResult, UndoLoad,
};

/// Wait until the player rests, and until `ready` allows it.
fn settle(player: &mut Player, ready: impl Fn(&Observation) -> bool) -> Observation {
    let start = Instant::now();
    loop {
        let seen = player.observe(true);
        if seen.problem != Problem::None {
            panic!("the player stopped: {:?}", seen.problem);
        }
        if seen.pending == Pending::None && ready(&seen) {
            return seen;
        }
        assert!(
            seen.phase == Phase::Playing || start.elapsed() < Duration::from_secs(120),
            "stuck in {:?} with {:?}",
            seen.phase,
            seen.pending
        );
        sleep(Duration::from_millis(1));
    }
}

fn act(player: &mut Player, action: Action) -> Observation {
    let name = match &action {
        Action::Open(_) => "open",
        Action::Pause => "pause",
        Action::Resume => "resume",
        Action::CaptureState => "save",
        Action::LoadState => "load",
        Action::UndoLoad => "undo",
        Action::Continue => "continue",
        Action::Restart => "restart",
        Action::Return { .. } => "end",
        _ => "other",
    };
    assert!(player.request(action), "{name} was refused");
    let seen = settle(player, |_| true);
    println!("{name} at {}: {:?}", seen.guest_ticks, seen.state_result);
    seen
}

fn main() {
    let mut arguments = std::env::args().skip(1);
    let mut path = |name| PathBuf::from(arguments.next().expect(name));
    let (game, profile, schedule) = (path("GAME"), path("PROFILE"), path("SCHEDULE"));
    let schedule = std::fs::read_to_string(schedule).expect("a readable schedule");
    if schedule.contains("rewind") {
        let speed = SpeedSettings::default();
        let rewind = SpeedSettings {
            rewind: true,
            ..speed
        };
        std::fs::create_dir_all(&profile).expect("a profile");
        rewind.save(&profile, speed).expect("the rewind setting");
    }
    let (mut player, _) = Player::connect(&profile, || ()).expect("a player");
    player.set_pause_on_disconnect(false);
    player.set_expansion_pak(Some(false));
    player.set_presence(0, Presence::Connected);
    player.set_pak(0, PakPreference::Manual(PakChoice::NoPak));
    for option in arguments {
        match option.split_once('=') {
            None if option == "expansion" => player.set_expansion_pak(Some(true)),
            None if option == "pak" => {
                player.set_pak(0, PakPreference::Manual(PakChoice::Controller));
            }
            Some(("card", card)) => {
                let source = Path::new(card).to_owned();
                let profile = profile.clone();
                assert!(player.request(Action::ImportCards { profile, source }));
                let seen = settle(&mut player, |seen| seen.card_install.is_some());
                assert!(matches!(
                    seen.card_install,
                    Some(CardInstall::Imported(Ok(_)))
                ));
            }
            _ => panic!("unknown option {option}"),
        }
    }
    assert!(player.open(game, profile, true, false));
    settle(&mut player, |seen| seen.phase == Phase::Paused);
    act(&mut player, Action::Resume);
    for line in schedule.lines() {
        let (due, what) = line.split_once(' ').expect("TICKS ACTION");
        let due: u64 = due.parse().expect("guest ticks");
        settle(&mut player, |seen| seen.guest_ticks >= due);
        match what {
            // A quick save goes on playing.
            "quicksave" => {
                let seen = act(&mut player, Action::CaptureState);
                assert_eq!(seen.state_result, StateResult::Captured);
            }
            // Go back three seconds, then play on.
            "rewind" => {
                player.set_rewind(true);
                loop {
                    let back = player.observe(true).rewind.unwrap_or_default();
                    assert_eq!(back.stopped, None);
                    if back.seconds >= 3 {
                        println!("rewind from {due}");
                        break;
                    }
                    sleep(Duration::from_millis(1));
                }
                player.set_rewind(false);
                settle(&mut player, |seen| seen.rewind.is_none());
            }
            "fast" | "normal" => player.set_fast_forward(what == "fast"),
            "end" => {
                act(
                    &mut player,
                    Action::Return {
                        discard_programming: false,
                    },
                );
                settle(&mut player, |seen| seen.phase == Phase::Home);
            }
            _ => {
                act(&mut player, Action::Pause);
                for step in what.split('+') {
                    let (action, result) = match step {
                        "pause" => {
                            sleep(Duration::from_millis(700));
                            continue;
                        }
                        "save" => (Action::CaptureState, StateResult::Captured),
                        "load" => (Action::LoadState, StateResult::Loaded),
                        "undo" => (Action::UndoLoad, StateResult::Undone),
                        "redo" => (Action::UndoLoad, StateResult::Loaded),
                        "continue" => (Action::Continue, StateResult::Loaded),
                        "restart" => (Action::Restart, StateResult::Restarted),
                        _ => panic!("unknown action {step}"),
                    };
                    let undoable = settle(&mut player, |_| true).undo_load != UndoLoad::Nothing;
                    assert!(undoable || !matches!(step, "undo" | "redo"));
                    let seen = act(&mut player, action);
                    // The player keeps newer progress: the rest of the line
                    // has nothing to go on from.
                    if matches!(
                        seen.state_result,
                        StateResult::ProtectProgress | StateResult::ProtectControllerPak
                    ) {
                        break;
                    }
                    assert_eq!(seen.state_result, result);
                }
                act(&mut player, Action::Resume);
            }
        }
    }
    player.finish().expect("progress is written");
}
