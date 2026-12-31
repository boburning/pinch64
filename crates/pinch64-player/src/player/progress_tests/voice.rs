// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

// Adapt the libretro voice_guest probe to stop after the first answer.
// That gives a repeatable rejection even on a very fast host.
const PIF_REPLY: u32 = 0xf00;
const VOICE_FRAMES: u32 = 0x1000;

/// A guest that uses a Voice Recognition Unit in controller 4 as ultralib's
/// `src/voice` does, at address 0 (codeword 0): init, a dictionary of two
/// words, each one 20-byte block then a status read that loads it, then poll
/// the unit's status and, once it has heard something, ask for the result,
/// read the 36 result bytes, after which the unit listens again, and copy
/// the reply to SRAM.
fn voice_guest() -> Vec<u8> {
    use guest::pif_frame;
    let pif_exchange = |frame| guest::pif_exchange(frame, PIF_REPLY);
    let write4 = |data: [u8; 4]| pif_frame(3, &[[7, 1, 0x0c, 0, 0].as_slice(), &data].concat(), 1);
    // Leading zero halfwords, then 3, 0, the word's halfwords and 0, as
    // little-endian halfwords.
    let word = |halfwords: [u16; 3]| {
        let mut block = vec![0u16; 4];
        block.extend([3, 0]);
        block.extend(halfwords);
        block.push(0);
        let data: Vec<u8> = block.iter().flat_map(|h| h.to_le_bytes()).collect();
        pif_frame(3, &[[23, 1, 0x0a, 0, 0].as_slice(), &data].concat(), 1)
    };
    let read2 = pif_frame(3, &[3, 3, 0x0b, 0, 0], 3);
    let frames = [
        write4([0, 0, 1, 0]),
        write4([2, 0, 2, 0]),
        word([0x0123, 0x0456, 0x0789]),
        read2.clone(),
        // Shift JIS あ, い and ア: this word has a readable name.
        word([0x82a0, 0x82a2, 0x8341]),
        write4([0, 0, 6, 0]),
        pif_frame(3, &[3, 37, 0x09, 0, 0], 37),
        write4([0, 0, 7, 0]),
    ];
    const READ2: u32 = 3;
    let frame = |index: u32| VOICE_FRAMES + 64 * index;
    let mut code = Vec::new();
    for index in 0..5 {
        code.extend(pif_exchange(frame(index)));
    }
    code.extend(guest::vi_ntsc(0x2000));
    // The status read also loads the second word.
    let top = code.len();
    code.extend(pif_exchange(frame(READ2)));
    // The status byte follows the three skipped channels and the packet's
    // five bytes. 7 means the unit heard something.
    code.extend([
        0x3c0c_a000,                   // t4 = uncached RDRAM
        0x918d_0000 | (PIF_REPLY + 8), // t5 = status
        0x340e_0007,                   // t6 = 7
    ]);
    let back = top as i32 - code.len() as i32 - 1;
    code.extend([0x15ae_0000 | (back as u32 & 0xffff), 0]); // poll until heard
    code.extend(pif_exchange(frame(5)));
    code.extend(pif_exchange(frame(6)));
    code.extend([
        0x3c08_a460,             // lui t0, PI
        0x3409_0000 | PIF_REPLY, // t1 = the reply
        0x3c0a_0800,             // t2 = SRAM, PI address 0x0800_0000
        0x340b_003f,             // t3 = 64 bytes minus one
        0xad09_0000,             // PI_DRAM_ADDR
        0xad0a_0004,             // PI_CART_ADDR
        0xad0b_0008,             // PI_RD_LEN copies RDRAM to SRAM
    ]);

    code.extend(pif_exchange(frame(7)));
    code.extend([0x1000_ffff, 0]);
    assert!(0x400 + 4 * code.len() as u32 <= PIF_REPLY);
    code.resize(((VOICE_FRAMES - 0x400) / 4) as usize, 0);
    code.extend(frames.concat());
    guest::rom(code)
}

#[test]
fn voice_state_continue_and_rewind() {
    for engine in [Engine::Exact, Engine::Fast] {
        let scratch = Scratch::new("voice");
        let mut fitted = Fitted::default();
        fitted.paks[3] = PakChoice::Voice;
        let mut active = boot_with(&scratch.0, "voice.z64", voice_guest(), fitted);
        active.session.set_engine(engine);
        active.presence.fill(Presence::Connected);
        let exchange = Exchange::default();
        active.step(&exchange, &|| {}, false);
        assert_eq!(active.session.machine().voice_words().unwrap().len(), 2);
        let mut picker = super::super::voice::Picker::default();
        for number in [Some(1), Some(2), None, Some(1)] {
            picker.press(VoiceAction::Next);
            assert_eq!(picker.apply(&mut active.session), None);
            assert_eq!(picker.feedback.as_ref().unwrap().number, number);
        }
        assert_eq!(active.capture_state(0), StateResult::Captured);
        active.restart(&exchange);
        picker.press(VoiceAction::Say);
        assert_eq!(picker.apply(&mut active.session), None);
        assert_eq!(picker.feedback.unwrap().result, VoiceResult::Changed);
        assert_eq!(active.load_state(0), StateResult::Loaded);
        assert_eq!(active.session.machine().voice_words().unwrap().len(), 2);
        let same = Mounted::new(&active.session, &active.progress);
        let plain = Mounted::for_launch([PakChoice::NoPak; 4], [None; 4], [false; 4]).unwrap();
        assert_eq!(plain.fits(same), Err(StateResult::DifferentPaks));
        assert_eq!(same.fits(plain), Err(StateResult::DifferentPaks));
        assert!(active.keep_end());
        active.restart(&exchange);
        assert_eq!(active.resume(), StateResult::Loaded);
        exchange.observation().phase = Phase::Playing;
        play_on(&mut active, &exchange, 25);
        assert_eq!(hold_rewind(&mut active, &exchange).stopped, None);
        assert_eq!(active.session.machine().voice_unit_port(), Some(3));
        assert_eq!(active.session.machine().voice_words().unwrap().len(), 2);
    }
}

#[test]
#[ignore = "requires Vulkan, run with PINCH64_ENGINE=accurate and fast"]
fn voice_from_player_to_guest_and_movie() {
    let _devices = desktop_io_test();
    let scratch = Scratch::new("voice-service");
    let rom = scratch.0.join("voice.z64");
    let bytes = voice_guest();
    fs::write(&rom, &bytes).unwrap();
    let mut player = Player::new(|| {}).unwrap();
    assert!(!player.voice_selected());
    assert!(!player.set_voice(0));
    player.set_presence(3, Presence::Connected);
    assert!(player.set_voice(3));
    assert!(!player.set_voice(2));
    assert!(player.open(rom, scratch.0.clone(), true, false));
    let opened = wait_for(&mut player, &|v| v.pending == Pending::None);
    assert_eq!(opened.phase, Phase::Paused, "{:?}", opened.problem);
    assert_eq!(opened.installed_paks[3], PakChoice::Voice);
    assert!(!player.voice_action(VoiceAction::Say));
    assert!(!player.request(Action::ChangePak(0, PakChoice::Voice, 0)));
    assert!(!player.request(Action::ChangePak(3, PakChoice::Rumble, 0)));
    let command = |player: &mut Player, action| {
        assert!(player.request(action));
        wait_for(player, &|v| v.pending == Pending::None)
    };
    assert_eq!(
        command(&mut player, Action::RecordMovie).movie,
        MovieStatus::Recording
    );
    command(&mut player, Action::Resume);
    wait_for(&mut player, &|v| v.revision.field >= 2);
    let mut press = |action, sequence| {
        assert!(player.voice_action(action));
        wait_for(&mut player, &|v| {
            v.voice.as_ref().is_some_and(|f| f.sequence == sequence)
        })
        .voice
        .unwrap()
    };
    let first = press(VoiceAction::Next, 1);
    assert_eq!((first.number, first.count, first.name), (Some(1), 2, None));
    let second = press(VoiceAction::Next, 2);
    assert_eq!(second.name.as_deref(), Some("あいア"));
    assert_eq!(press(VoiceAction::Say, 3).result, VoiceResult::Heard);
    assert_eq!(press(VoiceAction::Say, 4).result, VoiceResult::NotListening);
    let paused = command(&mut player, Action::Pause);
    assert_eq!(
        command(&mut player, Action::StopMovie).movie,
        MovieStatus::Saved(1)
    );
    let path = scratch.0.join("movies/1/input.movie");
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("\nvoice-unit 4\n"));
    let said: Vec<_> = text
        .lines()
        .filter(|line| line.starts_with("say "))
        .collect();
    assert_eq!(said.len(), 1);
    assert!(said[0].ends_with(" 1"));
    command(&mut player, Action::WatchMovie(1));
    let done = wait_for(&mut player, &|v| v.movie != MovieStatus::Watching);
    assert_eq!(done.movie, MovieStatus::Complete);
    assert_eq!(done.guest_ticks, paused.guest_ticks);
    // A controller entry for the unit's port is valid script syntax but
    // cannot be applied to this machine. Keep ordinary progress intact.
    let conflict = text.replacen("\nend ", "\n0 port 4 0x0000 0 0\nend ", 1);
    assert!(pinch64_host::movie::Movie::parse(&conflict).is_ok());
    fs::write(&path, conflict).unwrap();
    command(&mut player, Action::WatchMovie(1));
    let refused = wait_for(&mut player, &|v| v.movie != MovieStatus::Watching);
    assert_eq!(refused.movie, MovieStatus::Damaged);
    assert_eq!(refused.guest_ticks, paused.guest_ticks);
    fs::write(&path, text.replace("voice-unit 4", "voice-unit 3")).unwrap();
    let wrong = command(&mut player, Action::WatchMovie(1));
    assert_eq!(wrong.movie, MovieStatus::WrongHardware);
    assert_eq!(wrong.guest_ticks, paused.guest_ticks);
    player.finish().unwrap();
    let name = format!("{}.sav", pinch64_host::sha256_hex(&bytes));
    let save = fs::read(scratch.0.join("saves").join(name)).unwrap();
    // Three skipped channels, five packet bytes and 14 result bytes.
    assert_eq!(&save[22..24], &[1, 0]);
}
