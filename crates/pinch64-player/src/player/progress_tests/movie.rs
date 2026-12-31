// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

fn command(player: &mut Player, action: Action) -> Observation {
    assert!(player.request(action));
    wait_for(player, &|v| v.pending == Pending::None)
}

// The desktop service requires a Vulkan device. Run with a matching headless
// binary as described in the service guide, also on software Vulkan.
#[test]
#[ignore = "requires Vulkan and PINCH64_MOVIE_VERIFIER"]
fn solo_movies_replay_after_restart_without_publishing_replay_progress() {
    let _lock = desktop_io_test();
    let verifier = std::env::var_os("PINCH64_MOVIE_VERIFIER").unwrap();
    let scratch = Scratch::new("movie");
    let rom = scratch.0.join("probe.z64");
    let bytes = guest::probe::probe_with_prefix(guest::count_sram(0x3000), true, false, 0);
    fs::write(&rom, &bytes).unwrap();
    let save_name = format!("{}.sav", pinch64_host::sha256_hex(&bytes));
    let mut saves = Vec::new();
    for recording in [false, true] {
        let profile = scratch.0.join(if recording { "record" } else { "plain" });
        fs::create_dir(&profile).unwrap();
        let save = profile.join("saves").join(&save_name);
        let mut player = Player::new(|| {}).unwrap();
        player.set_presence(0, Presence::Connected);
        player.set_pak(0, PakPreference::Manual(PakChoice::Controller));
        player.set_presence(3, Presence::Connected);
        player.set_pak(3, PakPreference::Manual(PakChoice::Rumble));
        assert!(player.open(rom.clone(), profile.clone(), true, false));
        let opened = wait_for(&mut player, &|v| v.pending == Pending::None);
        assert_eq!(opened.phase, Phase::Paused, "{:?}", opened.problem);
        assert_eq!(opened.movie, MovieStatus::Off);
        assert!(!profile.join("movies").exists());
        for number in 1..=2 {
            let view = command(
                &mut player,
                if recording {
                    Action::RecordMovie
                } else {
                    Action::Restart
                },
            );
            assert_eq!(
                view.movie,
                if recording {
                    MovieStatus::Recording
                } else {
                    MovieStatus::Off
                }
            );
            assert_eq!(view.state_result, StateResult::Restarted);
            command(&mut player, Action::Resume);
            advance(&mut player, 0);
            player.set_keys(1 << 8, true, true);
            advance(&mut player, 1);
            player.set_keys(0, true, true);
            advance(&mut player, 2);
            command(&mut player, Action::Pause);
            let ordinary = fs::read(&save).unwrap();
            if recording {
                let stopped = command(
                    &mut player,
                    if number == 1 {
                        Action::StopMovie
                    } else {
                        Action::Restart
                    },
                );
                assert_eq!(stopped.movie, MovieStatus::Saved(number));
                let dir = profile.join("movies").join(number.to_string());
                let movie = dir.join("input.movie");
                let start = dir.join("start.sav");
                let card = dir.join("port1.mpk");
                let original_card = fs::read(&card).unwrap();
                let initial = fs::read(&start).unwrap();
                assert_ne!(ordinary, initial);
                let text = fs::read_to_string(&movie).unwrap();
                assert!(text.contains(" 0x8000 0 0"), "{text}");
                assert!(text.lines().last().unwrap().contains('x'), "{text}");
                let digest = text
                    .lines()
                    .last()
                    .unwrap()
                    .split_whitespace()
                    .nth(1)
                    .unwrap();
                let replay = |path: &Path, extra: &[&str]| {
                    let mut replay = std::process::Command::new(&verifier);
                    replay
                        .args([
                            "cartridge",
                            "run",
                            "--format",
                            "json",
                            "--render",
                            "--movie",
                        ])
                        .arg(path)
                        .arg("--save")
                        .arg(&start)
                        .arg("--controller-pak")
                        .arg(&card)
                        .args(["--port-rumble-pak", "4"]);
                    if text.contains("start boot expansion-pak") {
                        replay.arg("--expansion-pak");
                    }
                    if text.contains("\ntiming fast ") {
                        replay.arg("--fast");
                    }
                    replay.args(extra).arg(&rom).output().unwrap()
                };
                for extra in [&[][..], &["--roundtrip-after", "1"][..]] {
                    let output = replay(&movie, extra);
                    let json = String::from_utf8(output.stdout).unwrap();
                    assert!(
                        output.status.success(),
                        "{text} {json} {}",
                        String::from_utf8_lossy(&output.stderr)
                    );
                    let compact = json.split_whitespace().collect::<String>();
                    assert!(compact.contains("\"result\":\"complete\""), "{json}");
                    assert!(
                        compact.contains(&format!("\"state_digest\":\"{digest}\"")),
                        "{json}"
                    );
                }
                let changed = dir.join("changed.movie");
                fs::write(&changed, text.replacen(" 0x8000 0 0", " 0x4000 0 0", 1)).unwrap();
                let request = text
                    .lines()
                    .find(|line| line.contains(" 0x8000 0 0"))
                    .unwrap()
                    .split_whitespace()
                    .next()
                    .unwrap();
                let wrong = replay(&changed, &[]);
                assert!(!wrong.status.success());
                let reason = String::from_utf8_lossy(&wrong.stderr);
                assert!(
                    reason.contains(&format!("request {request} differs in state")),
                    "{reason}"
                );
                assert_eq!(fs::read(start).unwrap(), initial);
                assert_eq!(fs::read(card).unwrap(), original_card);
                assert_eq!(fs::read(&save).unwrap(), ordinary);
                eprintln!(
                    "movie {number}: {} requests matched, final {digest}",
                    text.lines()
                        .last()
                        .unwrap()
                        .split_whitespace()
                        .next()
                        .unwrap()
                        .parse::<usize>()
                        .unwrap()
                        + 1
                );
            } else {
                assert!(!profile.join("movies").exists());
            }
        }
        player.finish().unwrap();
        saves.push(fs::read(save).unwrap());
    }
    assert_eq!(saves[0], saves[1]);
}

#[test]
fn solo_movie_ends_before_changing_the_timeline_or_accessory() {
    use super::super::movie::Recording;
    use pinch64_host::movie::{Movie, Render};
    for action in [
        Action::LoadState,
        Action::Resume, // hold rewind during timed play
        Action::SetCheats(Cheats::parse("80003004 0001", 4 << 20).unwrap()),
        Action::ChangePak(0, PakChoice::Rumble, 0),
        Action::Return {
            discard_programming: false,
        },
    ] {
        let scratch = Scratch::new("movie-boundary");
        let profile = scratch.0.clone();
        let (sent, ready) = mpsc::channel();
        let mut player = Player::spawn(move |exchange, requests| {
            let mut game = waiting_game(&profile);
            game.presence[0] = Presence::Connected;
            game.movie =
                Some(Recording::capture(&game.session, &game.movies, Render::Off).unwrap());
            {
                let mut output = exchange.observation();
                output.phase = Phase::Paused;
                output.active_presence = game.presence;
                output.movie = MovieStatus::Recording;
                output.state_unkept = game.state_files.failed();
                output.states_kept = game.state_files.kept();
            }
            game.step(exchange, &|| {}, false);
            sent.send(game.session.machine().state_digest()).unwrap();
            run(exchange, requests, &|| {}, Some(game))
        })
        .unwrap();
        let digest = ready.recv_timeout(ADVANCE_TIMEOUT).unwrap();
        if matches!(action, Action::LoadState) {
            assert_eq!(
                command(&mut player, Action::CaptureState).movie,
                MovieStatus::Recording
            );
        }
        let rewind = matches!(action, Action::Resume);
        let result = if rewind {
            player.set_speed(SpeedSettings {
                rewind: true,
                ..Default::default()
            });
            command(&mut player, action);
            player.set_rewind(true);
            wait_for(&mut player, &|v| v.rewind.is_some())
        } else if matches!(action, Action::SetCheats(_)) {
            // Cheat changes arrive directly on the worker channel.
            player.requests.as_ref().unwrap().send(action).unwrap();
            wait_for(&mut player, &|v| v.movie != MovieStatus::Recording)
        } else {
            command(&mut player, action)
        };
        assert_eq!(result.movie, MovieStatus::Saved(1));
        let text = fs::read_to_string(scratch.0.join("movies/1/input.movie")).unwrap();
        let movie = Movie::parse(&text).unwrap();
        if !rewind {
            assert_eq!(movie.requests(), 1);
        }
        assert_eq!(
            movie.into_parts().3[0],
            pinch64_host::trace_line(0, &digest, None, &[])
        );
        player.finish().unwrap();
    }
}
