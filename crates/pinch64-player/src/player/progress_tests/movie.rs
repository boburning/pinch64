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
    let mut prefix = guest::count_sram(0x3000);
    // One AI DMA of authored guest bytes. Check PCM as well as scanout.
    prefix.push(0x3c08_a450);
    for (reg, value) in [(0x10, 1520), (0x14, 15), (8, 1), (0, 0x400), (4, 4096)] {
        prefix.extend(guest::store(reg, value));
    }
    let bytes = guest::probe::probe_with_prefix(prefix, true, false, 0);
    fs::write(&rom, &bytes).unwrap();
    let save_name = format!("{}.sav", pinch64_host::sha256_hex(&bytes));
    let mut saves = Vec::new();
    let mut resumed = Vec::new();
    for recording in [false, true] {
        let profile = scratch.0.join(if recording { "record" } else { "plain" });
        fs::create_dir(&profile).unwrap();
        fs::create_dir(profile.join("states")).unwrap();
        fs::write(profile.join("states/untouched"), b"keep").unwrap();
        crate::progress::create_card(&profile, 421).unwrap();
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
            // Preserve the short probe, then leave room to change speed and
            // step before the altered input on the second recording.
            let lead = if number == 1 { 0 } else { 12 };
            for step in 1..=lead {
                advance(&mut player, step);
            }
            player.set_keys(1 << 8, true, true);
            advance(&mut player, lead + 1);
            player.set_keys(0, true, true);
            advance(&mut player, lead + 2);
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
                let command_line = || {
                    let mut replay = std::process::Command::new(&verifier);
                    replay
                        .args(["cartridge", "run", "--format", "json", "--render"])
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
                    replay
                };
                let replay = |path: &Path, extra: &[&str]| {
                    command_line()
                        .arg("--movie")
                        .arg(path)
                        .args(extra)
                        .arg(&rom)
                        .output()
                        .unwrap()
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
                // Record the same literal inputs in the other direction. Play
                // the verifier's file in the worker below, using only the
                // numbered folder's frozen copies of the save and card.
                let (header, rows) = text.split_once("\ntrace\n").unwrap();
                let inputs = dir.join("probe.script");
                fs::write(
                    &inputs,
                    format!("{}\n", &header[header.find("program ").unwrap()..]),
                )
                .unwrap();
                let fresh = dir.join("headless.movie");
                let output = command_line()
                    .arg("--input")
                    .arg(inputs)
                    .arg("--fields")
                    .arg(rows.lines().count().to_string())
                    .arg("--movie-out")
                    .arg(&fresh)
                    .arg(&rom)
                    .output()
                    .unwrap();
                assert!(
                    output.status.success(),
                    "{}",
                    String::from_utf8_lossy(&output.stderr)
                );
                assert_eq!(fs::read_to_string(&fresh).unwrap(), text);
                fs::copy(fresh, &movie).unwrap();
                let before = kept_files(&profile);
                check_playback(
                    &mut player,
                    &profile,
                    number,
                    &text,
                    request.parse().unwrap(),
                );
                assert_eq!(fs::read(&start).unwrap(), initial);
                assert_eq!(fs::read(&card).unwrap(), original_card);
                fs::write(&card, &original_card[1..]).unwrap();
                assert_eq!(
                    command(&mut player, Action::WatchMovie(number)).movie,
                    MovieStatus::Media
                );
                fs::write(&card, &original_card).unwrap();
                fs::write(&start, &ordinary).unwrap();
                assert_eq!(
                    command(&mut player, Action::WatchMovie(number)).movie,
                    MovieStatus::Media
                );
                fs::write(&start, &initial).unwrap();
                assert_eq!(kept_files(&profile), before);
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
                if number == 2 {
                    command(&mut player, Action::Restart);
                }
            }
        }
        // The second restart is identical in both runs. Continue from
        // there after playback (or directly, in the control).
        command(&mut player, Action::Resume);
        // The worker can finish more than one timed request before
        // receiving the hold. Compare the first boundary at or beyond
        // the same guest time, independent of host scheduling.
        let mut held = advance(&mut player, 0);
        for step in 1..=10 {
            if held.guest_ticks >= 10_000_000 {
                break;
            }
            held = advance(&mut player, step);
        }
        assert!(held.guest_ticks >= 10_000_000);
        let paused = command(&mut player, Action::Pause);
        assert_eq!(
            command(&mut player, Action::CaptureState).state_result,
            StateResult::Captured
        );
        player.finish().unwrap(); // join the state writer before comparing bytes
        resumed.push((
            paused.guest_ticks,
            kept_files(&profile)
                .into_iter()
                .map(|(p, b)| (p.strip_prefix(&profile).unwrap().to_owned(), b))
                .collect::<Vec<_>>(),
        ));
        saves.push(fs::read(save).unwrap());
    }
    assert_eq!(saves[0], saves[1]);
    assert_eq!(resumed[0].0, resumed[1].0);
    assert_eq!(resumed[0].1.len(), resumed[1].1.len());
    for ((path, bytes), (other_path, other)) in resumed[0].1.iter().zip(&resumed[1].1) {
        assert_eq!(path, other_path);
        assert_eq!(Sha256::digest(bytes), Sha256::digest(other), "{path:?}");
    }
}

fn check_playback(player: &mut Player, profile: &Path, number: u32, text: &str, request: u32) {
    let dir = profile.join("movies").join(number.to_string());
    let movie = dir.join("input.movie");
    let changed = dir.join("changed.movie");
    let at = player.observe(false);
    assert_eq!(Player::movie_numbers(profile)[0], number);
    let start_movie = |player: &mut Player| {
        let playing = command(player, Action::WatchMovie(number));
        assert_eq!(playing.movie, MovieStatus::Watching);
        assert_eq!(playing.phase, Phase::Playing);
        assert!(!player.request(Action::CaptureState));
        assert!(playing.movie_position.is_some());
        assert!(playing.hold.is_none() && playing.fast_forward.is_none());
        assert!(!player.request(Action::Restart));
        assert!(!player.next_state_slot());
    };
    start_movie(player);
    let paused = command(player, Action::Pause);
    assert_eq!(paused.phase, Phase::Paused);
    assert_eq!(paused.movie, MovieStatus::Watching);
    assert!(!player.request(Action::LoadState));
    assert!(!player.request(Action::RecordMovie));
    assert_eq!(
        command(player, Action::StopMovie).movie,
        MovieStatus::Stopped
    );
    start_movie(player);
    command(player, Action::Pause);
    command(player, Action::Resume);
    player.set_keys(1 << 8, true, true);
    player.set_rewind(true);
    let mut shown = false;
    let until = Instant::now() + ADVANCE_TIMEOUT;
    let done = loop {
        let view = player.observe(false);
        if view.movie != MovieStatus::Watching {
            break view;
        }
        shown |= matches!(view.frame, FrameUpdate::Replace(_));
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(1));
    };
    player.set_rewind(false);
    player.set_keys(0, false, true);
    assert_eq!(done.movie, MovieStatus::Complete);
    assert!(shown);
    assert!(
        text.split_once("\ntrace\n")
            .unwrap()
            .1
            .lines()
            .any(|row| !row.ends_with(" -"))
    );
    assert_eq!(done.phase, Phase::Paused);
    assert_eq!(done.guest_ticks, at.guest_ticks);
    assert_eq!(done.revision.field, at.revision.field);

    if number == 2 {
        let total = text.split_once("\ntrace\n").unwrap().1.lines().count() as u32;
        // Take over before the recorded button change. Its picture, PCM
        // and later input must still verify on return.
        start_movie(player);
        advance(player, 0);
        advance(player, 1);
        let at_request = command(player, Action::Pause);
        assert!(at_request.movie_position.unwrap().0 < request);
        assert!(command(player, Action::Practice).practicing);
        wait_for(player, &|v| v.guest_ticks > at_request.guest_ticks);
        command(player, Action::Pause);
        command(player, Action::ReturnToMovie);
        assert_eq!(
            wait_for(player, &|v| v.movie != MovieStatus::Watching).movie,
            MovieStatus::Complete
        );
        assert_eq!(fs::read_to_string(&movie).unwrap(), text);

        let speed = player.speed();
        let settings = fs::read(profile.join("speed.bin")).ok();
        let restored = |v: &Observation| {
            assert_eq!(v.phase, Phase::Paused);
            assert_eq!(
                (v.guest_ticks, v.revision.field),
                (at.guest_ticks, at.revision.field)
            );
            assert!(v.movie_position.is_none() && v.hold.is_none() && v.fast_forward.is_none());
        };
        for stop_fast in [true, false] {
            start_movie(player);
            player.set_fast_forward(true);
            wait_for(player, &|v| v.fast_forward.is_some());
            let stopped = if stop_fast {
                command(player, Action::StopMovie)
            } else {
                let held = advance(player, 0);
                assert!(held.fast_forward.is_none());
                let (started, wait) = mpsc::channel();
                let (resume, gate) = mpsc::channel();
                player
                    .exchange
                    .observation()
                    .playback
                    .as_mut()
                    .unwrap()
                    .step_gate = Some((started, gate));
                assert!(player.request(Action::Advance));
                wait.recv_timeout(ADVANCE_TIMEOUT).unwrap();
                assert!(player.request(Action::Advance));
                assert!(player.request(Action::StopMovie));
                resume.send(()).unwrap();
                wait_for(player, &|v| v.pending == Pending::None)
            };
            assert_eq!(stopped.movie, MovieStatus::Stopped);
            restored(&stopped);
        }
        for expected in [MovieStatus::Complete, MovieStatus::Differs(request)] {
            if expected != MovieStatus::Complete {
                fs::copy(&changed, &movie).unwrap();
            }
            for fast in [true, false] {
                start_movie(player);
                player.set_keys(1 << 8, true, true);
                player.set_fast_forward(true);
                wait_for(player, &|v| v.fast_forward.is_some());
                if !fast {
                    let paused = command(player, Action::Pause);
                    assert!(paused.fast_forward.is_none());
                    assert!(!player.change_speed(
                        profile,
                        SpeedSettings {
                            fast_limit: 150,
                            ..speed
                        }
                    ));
                    command(player, Action::Resume);
                    let held = advance(player, 0);
                    let (mut count, length) = held.movie_position.unwrap();
                    assert_eq!(length, total);
                    assert!(count < request);
                    assert_eq!(player.observe(false).movie_position, held.movie_position);
                    // The terminal step publishes a result automatically.
                    // Only poll holds that last until the next command.
                    let last = if expected == MovieStatus::Complete {
                        total - 1
                    } else {
                        request
                    };
                    for step in 1..=last - count {
                        let view = advance(player, u64::from(step));
                        count += 1;
                        assert_eq!(view.movie_position, Some((count, total)));
                        assert_eq!(player.audio_queue().queued_frames, 0);
                    }
                    assert_eq!(count, last);
                    assert!(player.request(Action::Advance));
                }
                let result = wait_for(player, &|v| v.movie != MovieStatus::Watching);
                assert_eq!(result.movie, expected);
                restored(&result);
                eprintln!("fast={fast}, stepped={}, {:?}", !fast, result.movie);
            }
        }
        player.set_keys(0, false, true);
        assert_eq!(player.speed(), speed);
        assert_eq!(fs::read(profile.join("speed.bin")).ok(), settings);
    }
    fs::copy(&changed, &movie).unwrap();
    start_movie(player);
    let diff = wait_for(player, &|v| v.movie != MovieStatus::Watching);
    assert_eq!(diff.movie, MovieStatus::Differs(request));
    assert!(!player.request(Action::Practice));
    assert_eq!(player.observe(false).movie, MovieStatus::Differs(request));
    eprintln!("Player matched picture and PCM, changed input first differed at {request}");
    let timing = text.lines().find(|line| line.starts_with("timing "));
    let other_engine = if let Some(line) = timing {
        text.replace(&format!("{line}\n"), "")
    } else {
        text.replace("program ", "timing fast 8\nprogram ")
    };
    let core = text.lines().nth(1).unwrap();
    let program = text.lines().find(|l| l.starts_with("program ")).unwrap();
    for (bad, reason) in [
        (
            text.replace(program, &format!("program {}", "0".repeat(64))),
            MovieStatus::WrongGame,
        ),
        (
            text.replace("render 1", "render 2"),
            MovieStatus::WrongHardware,
        ),
        (
            text.replace(core, &format!("core {}", "0".repeat(64))),
            MovieStatus::WrongVersion,
        ),
        (
            text.replace("port 4 rumble", ""),
            MovieStatus::WrongHardware,
        ),
        (other_engine, MovieStatus::WrongEngine),
        (
            text.replace("pinch64-movie 2", "pinch64-movie 1"),
            MovieStatus::WrongVersion,
        ),
        (text[..text.len() - 8].to_string(), MovieStatus::Damaged),
        ("x".repeat(9 * 1024 * 1024 + 1), MovieStatus::TooLarge),
    ] {
        fs::write(&movie, bad).unwrap();
        let refused = command(player, Action::WatchMovie(number));
        assert_eq!(refused.movie, reason);
        assert_eq!(refused.phase, Phase::Paused);
        assert_eq!(refused.revision.timeline, diff.revision.timeline);
        assert_eq!(refused.guest_ticks, at.guest_ticks);
    }
    fs::write(&movie, text).unwrap();
}

#[test]
#[ignore = "requires Vulkan"]
fn solo_movies_count_requests_even_when_the_vi_stays_blank() {
    let _lock = desktop_io_test();
    let scratch = Scratch::new("blank-movie");
    let rom = scratch.0.join("blank.z64");
    // Wait forever without starting video. Every request reaches its budget.
    fs::write(&rom, guest::rom(vec![0x1000_ffff, 0])).unwrap();
    let mut player = Player::new(|| {}).unwrap();
    assert!(player.open(rom, scratch.0.clone(), true, false));
    wait_for(&mut player, &|v| v.pending == Pending::None);
    assert_eq!(
        command(&mut player, Action::RecordMovie).movie,
        MovieStatus::Recording
    );
    command(&mut player, Action::Resume);
    for step in 0..=5 {
        advance(&mut player, step);
    }
    command(&mut player, Action::Pause);
    assert_eq!(
        command(&mut player, Action::StopMovie).movie,
        MovieStatus::Saved(1)
    );
    command(&mut player, Action::WatchMovie(1));
    let held = advance(&mut player, 0);
    let (matched, total) = held.movie_position.unwrap();
    let stepped = advance(&mut player, 1);
    assert_eq!(stepped.movie_position, Some((matched + 1, total)));
    assert_eq!(stepped.revision.field, 0);
    assert!(stepped.hold.unwrap().blank);
    assert!(stepped.guest_ticks > held.guest_ticks);
    command(&mut player, Action::Pause);
    command(&mut player, Action::Resume);
    let done = wait_for(&mut player, &|v| v.movie != MovieStatus::Watching);
    assert_eq!(done.movie, MovieStatus::Complete);
    player.finish().unwrap();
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

#[test]
#[ignore = "requires Vulkan and PINCH64_MOVIE_VERIFIER"]
fn solo_movies_keep_transfer_pak_progress_separate() {
    use pinch64_host::sha256_hex;
    let _lock = desktop_io_test();
    let verifier = std::env::var_os("PINCH64_MOVIE_VERIFIER").unwrap();
    let scratch = Scratch::new("transfer-movie");
    let gb = scratch.0.join("timer.gb");
    let mut timer = vec![0; 0x8000];
    timer[0x147] = 0x10;
    timer[0x149] = 2;
    fs::write(&gb, &timer).unwrap();
    let hash = sha256_hex(&timer);
    for channel in 0..4 {
        let profile = scratch.0.join(channel.to_string());
        fs::create_dir(&profile).unwrap();
        let game = profile.join("counter.z64");
        let mut code = guest::vi_ntsc(0x2000);
        code.extend(guest::count_game_boy(channel, 0xe00, 0x1000));
        code.extend([0x1000_ffff, 0]);
        assert!(code.len() <= 0xa00 / 4);
        code.resize(0xa00 / 4, 0);
        code.extend(guest::game_boy_counter_frames(channel as usize));
        code.resize(0xc40 / 4, 0);
        let mut image = guest::rom(code);
        image[0x3f] = 0;
        fs::write(&game, image).unwrap();
        let mut player = Player::new(|| {}).unwrap();
        for port in 0..4 {
            player.set_presence(port, Presence::Connected);
            assert!(player.set_transfer_pak(port, (port == channel as usize).then(|| gb.clone())));
        }
        assert!(player.open(game.clone(), profile.clone(), true, false));
        let opened = wait_for(&mut player, &|v| v.pending == Pending::None);
        assert_eq!(opened.phase, Phase::Paused, "{:?}", opened.problem);
        let play = |player: &mut Player| {
            command(player, Action::Resume);
            advance(player, 0);
            advance(player, 1);
            for step in 2..=6 {
                advance(player, step);
            }
            command(player, Action::Pause)
        };
        // Let the running clock pass its initial latch on port 1.
        let first = if channel == 0 {
            command(&mut player, Action::Resume);
            wait_for(&mut player, &|v| {
                v.guest_ticks > pinch64_core::GUEST_TICKS_PER_SECOND
            });
            command(&mut player, Action::Pause)
        } else {
            play(&mut player)
        };
        let live = profile.join("gameboy").join(format!("{hash}.sav"));
        assert_eq!(fs::read(&live).unwrap()[0], 1);
        assert_eq!(
            command(&mut player, Action::RecordMovie).movie,
            MovieStatus::Recording
        );
        let paused = play(&mut player);
        assert_eq!(
            command(&mut player, Action::StopMovie).movie,
            MovieStatus::Saved(1)
        );
        let ordinary = fs::read(&live).unwrap();
        assert_eq!(ordinary[0], 2);
        let dir = profile.join("movies/1");
        let port = channel + 1;
        let copy = dir.join(format!("port{port}.sav"));
        let initial = fs::read(&copy).unwrap();
        assert_eq!(initial[0], 1);
        let movie = dir.join("input.movie");
        let text = fs::read_to_string(&movie).unwrap();
        let second = pinch64_core::GUEST_TICKS_PER_SECOND;
        assert_eq!(u64::from(initial[8192]), first.guest_ticks / second);
        assert_eq!(initial[8192 + 20], 0);
        let ticks = first.guest_ticks % second;
        assert_ne!(ticks, 0);
        assert!(
            text.contains(&format!(
                "transfer {hash} gbsave {} gbclock {ticks}",
                sha256_hex(&initial)
            )),
            "{text}"
        );
        assert_eq!(text.matches("transfer none").count(), 3);
        let mut verify = std::process::Command::new(&verifier);
        verify
            .args([
                "cartridge",
                "run",
                "--format",
                "json",
                "--render",
                "--movie",
            ])
            .arg(&movie);
        for p in 1..=4 {
            verify.arg("--transfer-pak").arg(if p == port {
                format!("{p}={}", gb.display())
            } else {
                format!("{p}=none")
            });
        }
        if text.contains("start boot expansion-pak") {
            verify.arg("--expansion-pak");
        }
        if text.contains("\ntiming fast ") {
            verify.arg("--fast");
        }
        let output = verify
            .arg("--game-boy-save")
            .arg(format!("{port}={}", copy.display()))
            .arg(&game)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{text} {} {}",
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&output.stdout)
        );
        let compact = String::from_utf8_lossy(&output.stdout)
            .split_whitespace()
            .collect::<String>();
        let digest = text
            .lines()
            .last()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap();
        assert!(compact.contains("\"result\":\"complete\""), "{compact}");
        assert!(
            compact.contains(&format!("\"state_digest\":\"{digest}\"")),
            "{compact}"
        );
        command(&mut player, Action::WatchMovie(1));
        advance(&mut player, 0);
        advance(&mut player, 1);
        let anchor = command(&mut player, Action::Pause);
        assert!(command(&mut player, Action::Practice).practicing);
        wait_for(&mut player, &|v| v.guest_ticks > anchor.guest_ticks);
        command(&mut player, Action::Pause);
        command(&mut player, Action::ReturnToMovie);
        let done = wait_for(&mut player, &|v| v.movie != MovieStatus::Watching);
        assert_eq!(done.movie, MovieStatus::Complete);
        assert_eq!(done.guest_ticks, paused.guest_ticks);
        assert_eq!(fs::read(&copy).unwrap(), initial);
        // A different cartridge identity must fail before running a request.
        fs::write(&movie, text.replace(&hash, &"0".repeat(64))).unwrap();
        assert_eq!(
            command(&mut player, Action::WatchMovie(1)).movie,
            MovieStatus::TransferPak
        );
        fs::write(&movie, text).unwrap();
        fs::remove_file(&copy).unwrap();
        for (bytes, reason) in [
            (None, MovieStatus::TransferPak),
            (Some(ordinary.clone()), MovieStatus::TransferPak),
            (
                Some(vec![0; pinch64_host::game_boy_save::MAX_SAVE_BYTES + 1]),
                MovieStatus::TooLarge,
            ),
        ] {
            if let Some(bytes) = bytes {
                fs::write(&copy, bytes).unwrap();
            }
            assert_eq!(command(&mut player, Action::WatchMovie(1)).movie, reason);
        }
        assert_eq!(fs::read(&live).unwrap(), ordinary);
        player.finish().unwrap();
        let closed = fs::read(&live).unwrap();
        assert_eq!(closed[0], 2);
        assert_eq!(
            u64::from(closed[8192]),
            (first.guest_ticks + paused.guest_ticks) / second
        );
        eprintln!("port {port} matched at {ticks} ticks into the second");
    }
}

#[test]
#[ignore = "requires Vulkan"]
fn solo_movies_retry_from_the_checked_request_after_a_failed_attempt() {
    let _lock = desktop_io_test();
    let scratch = Scratch::new("practice");
    let profile = &scratch.0;
    let rom = profile.join("count.z64");
    // Each lap changes the save and polls the actual Joybus controller.
    let mut code = guest::vi_ntsc(guest::probe::FB);
    let start = code.len();
    code.extend(guest::count_sram(0x3000));
    code.extend(guest::pif_exchange(
        guest::probe::FRAMES,
        guest::probe::REPLY,
    ));
    let back = start as i32 - code.len() as i32 - 1;
    code.extend([0x1000_0000 | (back as u32 & 0xffff), 0]);
    code.resize(((guest::probe::FRAMES - 0x400) / 4) as usize, 0);
    code.extend(guest::pif_frame(0, &[1, 4, 1], 4));
    fs::write(&rom, guest::rom(code)).unwrap();
    crate::progress::create_card(profile, 421).unwrap();
    let mut player = Player::new(|| {}).unwrap();
    player.set_presence(0, Presence::Connected);
    player.set_pak(0, PakPreference::Manual(PakChoice::Controller));
    assert!(player.open(rom, profile.clone(), true, false));
    wait_for(&mut player, &|v| v.pending == Pending::None);
    assert_eq!(
        command(&mut player, Action::RecordMovie).movie,
        MovieStatus::Recording
    );
    command(&mut player, Action::Resume);
    for step in 0..=10 {
        advance(&mut player, step);
    }
    let original = command(&mut player, Action::Pause);
    assert_eq!(
        command(&mut player, Action::StopMovie).movie,
        MovieStatus::Saved(1)
    );

    fn contents(path: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
        let mut files = std::collections::BTreeMap::new();
        for entry in fs::read_dir(path).unwrap() {
            let file = entry.unwrap().path();
            if file.is_dir() {
                files.extend(contents(&file));
            } else {
                files.insert(file.clone(), fs::read(file).unwrap());
            }
        }
        files
    }
    let before = contents(profile);
    let text = fs::read_to_string(profile.join("movies/1/input.movie")).unwrap();
    let trace = text.split_once("\ntrace\n").unwrap().1;
    if let Ok(engine) = std::env::var("PINCH64_ENGINE") {
        assert_eq!(text.contains("\ntiming fast "), engine == "fast");
    }
    let exchange = player.exchange.clone();
    for stop in [false, true] {
        command(&mut player, Action::WatchMovie(1));
        assert!(!player.request(Action::Practice));
        advance(&mut player, 0);
        advance(&mut player, 1);
        let moment = command(&mut player, Action::Pause);
        let (matched, total) = moment.movie_position.unwrap();
        assert!(matched > 0 && matched < total);
        let digest = trace
            .lines()
            .nth(matched as usize - 1)
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap();
        for attempt in 0..3 {
            player.set_keys(1 << 8, true, true);
            let playing = command(&mut player, Action::Practice);
            assert!(playing.practicing && !playing.practice_failed);
            assert_eq!(playing.movie_position, moment.movie_position);
            let (state, save) = exchange
                .observation()
                .playback
                .as_ref()
                .unwrap()
                .practice_start
                .unwrap();
            assert_eq!(
                state.iter().map(|b| format!("{b:02x}")).collect::<String>(),
                digest
            );
            assert!(!player.request(Action::CaptureState));
            assert!(!player.next_state_slot());
            assert!(!player.request(Action::Advance));
            player.set_rewind(true);
            player.set_gameshark(true);
            assert!(!exchange.rewind.load(Ordering::Relaxed));
            assert!(!exchange.gameshark.load(Ordering::Relaxed));
            player.set_keys(1 << 8, true, true);
            let poll = || {
                exchange
                    .observation()
                    .playback
                    .as_ref()
                    .unwrap()
                    .practice_poll
            };
            wait_for(&mut player, &|v| {
                v.guest_ticks > moment.guest_ticks && poll().is_some_and(|(_, b)| b != save)
            });
            assert_eq!(poll().unwrap().0, 0, "held A must not reach the guest");
            player.set_rewind(false);
            player.set_keys(0, true, true);
            player.set_keys(1 << 8, true, true);
            wait_for(&mut player, &|_| {
                poll().is_some_and(|(buttons, _)| buttons == 0x80)
            });
            assert_eq!(player.audio_queue().queued_frames, 0);
            if attempt == 0 {
                let (started, wait) = mpsc::channel();
                let (resume, gate) = mpsc::channel();
                exchange
                    .observation()
                    .playback
                    .as_mut()
                    .unwrap()
                    .fail_attempt = Some((started, gate));
                wait.recv_timeout(ADVANCE_TIMEOUT).unwrap();
                // A focus pause can arrive before failure is published.
                if stop {
                    assert!(player.request(Action::Pause));
                }
                resume.send(()).unwrap();
                let failed = wait_for(&mut player, &|v| {
                    v.phase == Phase::Paused && v.pending == Pending::None
                });
                assert!(failed.practice_failed);
                assert_eq!(failed.phase, Phase::Paused);
                assert_eq!(failed.guest_ticks, moment.guest_ticks);
                assert_eq!(failed.movie_position, moment.movie_position);
            } else {
                let paused = command(&mut player, Action::Pause);
                assert!(paused.practicing);
                assert_eq!(paused.movie_position, moment.movie_position);
                assert!(!player.request(Action::LoadState));
                assert!(!player.request(Action::RecordMovie));
                assert!(!player.change_cheats(vec![]));
                assert!(!player.request(Action::GoOnAlone));
                assert!(!player.change_speed(
                    profile,
                    SpeedSettings {
                        fast_limit: 150,
                        ..player.speed()
                    }
                ));
                assert!(!player.request(Action::End { lose_place: false }));
            }
            assert!(before == contents(profile));
        }
        let done = if stop {
            command(&mut player, Action::StopMovie)
        } else {
            command(&mut player, Action::ReturnToMovie);
            wait_for(&mut player, &|v| v.movie != MovieStatus::Watching)
        };
        assert_eq!(
            done.movie,
            if stop {
                MovieStatus::Stopped
            } else {
                MovieStatus::Complete
            }
        );
        assert_eq!(done.phase, Phase::Paused);
        assert_eq!(done.guest_ticks, original.guest_ticks);
        assert_eq!(done.revision.field, original.revision.field);
        assert!(before == contents(profile));
    }
    player.finish().unwrap();
}
