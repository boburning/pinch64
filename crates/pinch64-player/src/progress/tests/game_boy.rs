// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

const RAM: usize = 0x2000;
const FRAMES: u32 = 0xe00;
const REPLY: u32 = 0x1000;

/// A game that adds one to the first byte of the Game Boy cartridge's RAM
/// through controller `channel + 1`'s Transfer Pak, then idles. It has no
/// cartridge save of its own.
fn counter_game(scratch: &Scratch, channel: u32) -> PathBuf {
    let game = scratch.0.join(format!("counter-{channel}.z64"));
    let mut code = guest::count_game_boy(channel, FRAMES, REPLY);
    code.extend([0x1000_ffff, 0]);
    assert!(0x400 + 4 * code.len() as u32 <= FRAMES);
    code.resize(((FRAMES - 0x400) / 4) as usize, 0);
    code.extend(guest::game_boy_counter_frames(channel as usize));
    code.resize(((REPLY + 0x40 - 0x400) / 4) as usize, 0);
    let mut image = guest::rom(code);
    image[0x3f] = 0;
    fs::write(&game, image).unwrap();
    game
}

/// A 32 KiB Game Boy ROM with this cartridge type and RAM size code.
fn game_boy_rom(scratch: &Scratch, name: &str, kind: u8, ram: u8) -> PathBuf {
    let mut rom = vec![0; 0x8000];
    rom[0x147] = kind;
    rom[0x149] = ram;
    // The header checksum a ZIP member needs (Pan Docs, 014D).
    rom[0x14d] = rom[0x134..=0x14c]
        .iter()
        .fold(0u8, |sum, byte| sum.wrapping_sub(*byte).wrapping_sub(1));
    let path = scratch.0.join(name);
    fs::write(&path, rom).unwrap();
    path
}

fn save_of(profile: &Path, rom: &Path) -> PathBuf {
    let digest = pinch64_host::sha256_hex(&fs::read(rom).unwrap());
    profile.join("gameboy").join(format!("{digest}.sav"))
}

fn boot_transfer(
    game: &Path,
    profile: &Path,
    roms: [Option<&Path>; PORTS],
) -> Result<(CartridgeSession, Progress), Problem> {
    boot_transfer_at(game, profile.into(), roms)
}

fn boot_transfer_at(
    game: &Path,
    home: SaveHome,
    roms: [Option<&Path>; PORTS],
) -> Result<(CartridgeSession, Progress), Problem> {
    let paks = roms.map(|rom| {
        if rom.is_some() {
            PakChoice::Transfer
        } else {
            PakChoice::NoPak
        }
    });
    Progress::boot(
        open_image(game),
        game,
        home,
        LaunchHardware::default(),
        paks,
        [None; PORTS],
        42,
        &roms.map(|rom| {
            rom.filter(|path| !path.as_os_str().is_empty())
                .map(Path::to_owned)
        }),
    )
}

/// Run fields with every controller connected until `done`.
fn run_until(session: &mut CartridgeSession, done: impl Fn(&CartridgeSession) -> bool) {
    let neutral = pinch64_core::ControllerState::default();
    for _ in 0..10 {
        let field = session.run_field_with_controllers(neutral, [Some(neutral); 3]);
        assert!(
            !matches!(field, pinch64_host::CartridgeField::Halted(_)),
            "{field:?}"
        );
        if done(session) {
            return;
        }
    }
    panic!("the guest did not finish");
}

fn first_byte(session: &CartridgeSession, port: usize) -> u8 {
    session.game_boy_save_file(port, 0).unwrap()[0]
}

#[test]
fn ram_is_written_as_it_changes_and_a_timer_as_the_session_ends() {
    let scratch = scratch("game-boy-save");
    let game = counter_game(&scratch, 0);
    let rom = game_boy_rom(&scratch, "timer.gb", 0x10, 2);
    let profile = scratch.0.join("profile");
    let save = save_of(&profile, &rom);
    let roms = [Some(rom.as_path()), None, None, None];
    let (mut session, mut owner) = boot_transfer(&game, &profile, roms).unwrap();
    assert!(transfer_pak(&session, 0).is_some_and(|cartridge| cartridge.is_some()));
    assert_eq!(
        owner.game_boy_saves()[0].as_deref(),
        save.file_stem().unwrap().to_str()
    );

    // A new save waits for the guest's first change.
    owner.sync(&session).unwrap();
    assert!(!save.exists());
    assert!(!owner.game_boy_unsaved(&session));
    run_until(&mut session, |session| first_byte(session, 0) == 1);
    assert!(owner.game_boy_unsaved(&session));
    owner.sync(&session).unwrap();
    let written = fs::read(&save).unwrap();
    assert_eq!(written.len(), RAM + CLOCK_FOOTER_BYTES);
    assert_eq!(written[0], 1);
    assert!(!owner.game_boy_unsaved(&session));

    // More than a guest second later, play leaves the timer to the end.
    let neutral = pinch64_core::ControllerState::default();
    for _ in 0..70 {
        session.run_field_with_controllers(neutral, [Some(neutral); 3]);
    }
    owner.sync(&session).unwrap();
    assert_eq!(fs::read(&save).unwrap(), written);
    assert!(owner.game_boy_unsaved(&session));
    owner.sync_closing(&session).unwrap();
    let closed = fs::read(&save).unwrap();
    assert_eq!(closed[..RAM], written[..RAM]);
    assert_ne!(closed[RAM..RAM + 40], written[RAM..RAM + 40]);
    assert!(!owner.game_boy_unsaved(&session));

    // With nothing new, ending again leaves the file alone, even one
    // changed outside; a recheck then reports that change and blocks.
    fs::write(&save, b"elsewhere").unwrap();
    owner.sync_closing(&session).unwrap();
    owner.recheck_published();
    let failure = owner.sync_closing(&session).unwrap_err();
    assert_eq!(failure.conflicts, 1 << GAME_BOY_SLOT);
    assert!(failure.blocks());
    assert_eq!(fs::read(&save).unwrap(), b"elsewhere");

    // The next session starts from the file: RAM and timer.
    drop((session, owner));
    fs::write(&save, &closed).unwrap();
    let (mut session, _owner) = boot_transfer(&game, &profile, roms).unwrap();
    assert_eq!(
        session.game_boy_save_file(0, 0).unwrap()[RAM..RAM + 40],
        closed[RAM..RAM + 40]
    );
    run_until(&mut session, |session| first_byte(session, 0) == 2);
}

#[test]
fn a_save_that_stood_still_keeps_its_recovery_copy() {
    let scratch = scratch("game-boy-whole");
    let game = counter_game(&scratch, 0);
    let rom = game_boy_rom(&scratch, "timer.gb", 0x10, 2);
    let profile = scratch.0.join("profile");
    let save = save_of(&profile, &rom);
    let roms = [Some(rom.as_path()), None, None, None];
    let (mut session, mut owner) = boot_transfer(&game, &profile, roms).unwrap();
    run_until(&mut session, |session| first_byte(session, 0) == 1);
    owner.sync(&session).unwrap();
    let whole = fs::read(&save).unwrap();
    for _ in 0..600 {
        owner.sync(&session).unwrap();
    }
    // The timer makes each of these another version.
    let neutral = pinch64_core::ControllerState::default();
    for _ in 0..4 {
        for _ in 0..70 {
            session.run_field_with_controllers(neutral, [Some(neutral); 3]);
        }
        owner.sync_closing(&session).unwrap();
    }
    let history = save.with_added_extension("previous");
    assert_eq!(fs::read_dir(&history).unwrap().count(), 3);
    let copy = history.join(pinch64_host::previous_save_name(&whole));
    assert_eq!(fs::read(copy).unwrap(), whole);
}

#[test]
fn each_controller_keeps_its_cartridge_and_a_file_from_another_emulator() {
    let scratch = scratch("game-boy-ports");
    let game = counter_game(&scratch, 2);
    let battery = game_boy_rom(&scratch, "battery.gb", 0x03, 2);
    let timer = game_boy_rom(&scratch, "timer.gb", 0x10, 2);
    let profile = scratch.0.join("profile");
    // A RAM-only file for a cartridge with a timer, as cart readers write.
    let timer_save = save_of(&profile, &timer);
    fs::create_dir_all(timer_save.parent().unwrap()).unwrap();
    let mut legacy = vec![0; RAM];
    legacy[0] = 0x41;
    fs::write(&timer_save, &legacy).unwrap();

    let roms = [None, Some(battery.as_path()), Some(timer.as_path()), None];
    let (mut session, mut owner) = boot_transfer(&game, &profile, roms).unwrap();
    assert_eq!(first_byte(&session, 2), 0x41);
    run_until(&mut session, |session| first_byte(session, 2) == 0x42);
    owner.sync(&session).unwrap();
    // Only the cartridge the guest changed is written, in the 48-byte form.
    assert!(!save_of(&profile, &battery).exists());
    let written = fs::read(&timer_save).unwrap();
    assert_eq!(written.len(), RAM + CLOCK_FOOTER_BYTES);
    assert_eq!(written[0], 0x42);
    owner.sync_closing(&session).unwrap();
    assert!(!save_of(&profile, &battery).exists());
}

#[test]
fn a_damaged_or_split_zip_cannot_mount_as_a_raw_cartridge() {
    let scratch = scratch("game-boy-invalid-zip");
    let game = counter_game(&scratch, 0);
    let profile = scratch.0.join("profile");
    // Both containers would pass the core's raw ROM size and mapper checks.
    for (name, prefix) in [("bad.ZiP", [0; 4]), ("split.gb", *b"PK\x07\x08")] {
        let path = scratch.0.join(name);
        let mut bytes = vec![0; 0x8000];
        bytes[..4].copy_from_slice(&prefix);
        fs::write(&path, bytes).unwrap();
        assert!(matches!(
            boot_transfer(&game, &profile, [Some(&path), None, None, None]),
            Err(Problem::ReadGameBoy)
        ));
    }
}

#[test]
fn a_zipped_cartridge_shares_the_save_of_its_raw_rom() {
    use std::io::Write;
    let scratch = scratch("game-boy-zip");
    let game = counter_game(&scratch, 0);
    let rom = game_boy_rom(&scratch, "battery.gb", 0x03, 2);
    let zipped = scratch.0.join("battery.zip");
    let mut writer = zip::ZipWriter::new(fs::File::create(&zipped).unwrap());
    writer
        .start_file("battery.gb", zip::write::SimpleFileOptions::default())
        .unwrap();
    writer.write_all(&fs::read(&rom).unwrap()).unwrap();
    writer.finish().unwrap();
    let profile = scratch.0.join("profile");
    let save = save_of(&profile, &rom);
    fs::create_dir_all(save.parent().unwrap()).unwrap();
    let mut earlier = vec![0; RAM];
    earlier[0] = 7;
    fs::write(&save, &earlier).unwrap();
    let (session, owner) =
        boot_transfer(&game, &profile, [Some(&zipped), None, None, None]).unwrap();
    assert_eq!(first_byte(&session, 0), 7);
    assert_eq!(
        owner.game_boy_saves()[0].as_deref(),
        save.file_stem().unwrap().to_str()
    );

    // A ZIP without a Game Boy cartridge is reported as one that can't be read.
    let empty = scratch.0.join("empty.zip");
    zip::ZipWriter::new(fs::File::create(&empty).unwrap())
        .finish()
        .unwrap();
    assert!(matches!(
        boot_transfer(&game, &profile, [Some(&empty), None, None, None]),
        Err(Problem::ReadGameBoy)
    ));
}

#[test]
fn a_cartridge_without_a_save_or_an_empty_pak_opens_no_file() {
    let scratch = scratch("game-boy-no-save");
    let game = counter_game(&scratch, 0);
    let plain = game_boy_rom(&scratch, "plain.gb", 0x00, 0);
    let profile = scratch.0.join("profile");
    let empty = Path::new("");
    let (session, mut owner) =
        boot_transfer(&game, &profile, [Some(&plain), Some(empty), None, None]).unwrap();
    assert!(transfer_pak(&session, 0).is_some_and(|cartridge| cartridge.is_some()));
    assert!(transfer_pak(&session, 1).is_some_and(|cartridge| cartridge.is_none()));
    assert_eq!(owner.game_boy_saves(), [None, None, None, None]);
    owner.sync_closing(&session).unwrap();
    assert!(!profile.join("gameboy").exists());
}

#[test]
fn a_cartridge_has_one_writer_and_stays_for_the_session() {
    let scratch = scratch("game-boy-owner");
    let game = counter_game(&scratch, 0);
    let rom = game_boy_rom(&scratch, "battery.gb", 0x03, 2);
    let profile = scratch.0.join("profile");
    let save = save_of(&profile, &rom);

    assert!(matches!(
        boot_transfer(&game, &profile, [Some(&rom), Some(&rom), None, None]),
        Err(Problem::GameBoyInUse)
    ));
    let (mut session, mut owner) =
        boot_transfer(&game, &profile, [Some(&rom), None, None, None]).unwrap();
    assert!(matches!(
        boot_transfer(&game, &profile, [None, Some(&rom), None, None]),
        Err(Problem::GameBoyInUse)
    ));
    // No live insertion, removal or replacement.
    for (port, choice) in [
        (0, PakChoice::NoPak),
        (0, PakChoice::Rumble),
        (1, PakChoice::Transfer),
    ] {
        assert_eq!(
            owner.change_pak(&mut session, port, choice, port),
            PakResult::Unavailable
        );
    }
    assert!(transfer_pak(&session, 0).is_some());
    drop((session, owner));

    // A save of the wrong length, or a missing ROM, stops the launch and
    // leaves the file as it was.
    fs::write(&save, [7; 100]).unwrap();
    assert!(matches!(
        boot_transfer(&game, &profile, [Some(&rom), None, None, None]),
        Err(Problem::ReadGameBoy)
    ));
    assert_eq!(fs::read(&save).unwrap(), [7; 100]);
    let missing = scratch.0.join("missing.gb");
    assert!(matches!(
        boot_transfer(&game, &profile, [Some(&missing), None, None, None]),
        Err(Problem::ReadGameBoy)
    ));
    // The save cannot be the ROM itself.
    fs::remove_file(&save).unwrap();
    fs::hard_link(&rom, &save).unwrap();
    assert!(matches!(
        boot_transfer(&game, &profile, [Some(&rom), None, None, None]),
        Err(Problem::ReadSave)
    ));
}

#[test]
fn a_file_differing_only_in_form_is_not_rewritten_until_progress_changes() {
    let scratch = scratch("game-boy-form");
    let game = counter_game(&scratch, 1);
    // MBC2 keeps four bits a cell; another emulator may store the high bits set.
    let cells = game_boy_rom(&scratch, "cells.gb", 0x06, 0);
    // An older 44-byte footer: halted on day 3 at 01:02:03, 32-bit time.
    let timer = game_boy_rom(&scratch, "timer.gb", 0x10, 2);
    let fresh = game_boy_rom(&scratch, "fresh.gb", 0x0f, 0);
    let profile = scratch.0.join("profile");
    fs::create_dir_all(profile.join("gameboy")).unwrap();
    let cells_file = vec![0xf5; 512];
    fs::write(save_of(&profile, &cells), &cells_file).unwrap();
    let mut short = vec![0; RAM];
    for register in [3u8, 2, 1, 3, 0x40, 3, 2, 1, 3, 0x40] {
        short.extend(u32::from(register).to_le_bytes());
    }
    short.extend(7u32.to_le_bytes());
    fs::write(save_of(&profile, &timer), &short).unwrap();

    let roms = [
        Some(fresh.as_path()),
        Some(cells.as_path()),
        Some(timer.as_path()),
        None,
    ];
    let (mut session, mut owner) = boot_transfer(&game, &profile, roms).unwrap();
    assert_eq!(session.game_boy_save_file(1, 0).unwrap(), vec![0x05; 512]);
    owner.sync_closing(&session).unwrap();
    assert_eq!(fs::read(save_of(&profile, &cells)).unwrap(), cells_file);
    let neutral = pinch64_core::ControllerState::default();
    for _ in 0..70 {
        session.run_field_with_controllers(neutral, [Some(neutral); 3]);
    }
    // The guest wrote its 32-cell block, cell 0 counted and the rest
    // zero; the timers ran a guest second.
    owner.sync(&session).unwrap();
    let mut counted = vec![0x05; 512];
    counted[..32].fill(0);
    counted[0] = 0x06;
    assert_eq!(fs::read(save_of(&profile, &cells)).unwrap(), counted);
    assert_eq!(fs::read(save_of(&profile, &timer)).unwrap(), short);
    // A halted timer did not move, so ending writes nothing for it, and
    // a timer that was never saved and keeps no RAM gets its file.
    assert!(owner.game_boy_unsaved(&session));
    owner.sync_closing(&session).unwrap();
    assert_eq!(fs::read(save_of(&profile, &timer)).unwrap(), short);
    assert_eq!(
        fs::read(save_of(&profile, &fresh)).unwrap().len(),
        CLOCK_FOOTER_BYTES
    );
    assert!(!owner.game_boy_unsaved(&session));
}

#[test]
fn a_new_timer_cartridge_with_ram_gets_its_file_only_from_a_ram_change() {
    let scratch = scratch("game-boy-new-timer");
    // The counter addresses controller 4; controller 1's cartridge is untouched.
    let game = counter_game(&scratch, 3);
    let rom = game_boy_rom(&scratch, "timer.gb", 0x10, 2);
    let profile = scratch.0.join("profile");
    let (mut session, mut owner) =
        boot_transfer(&game, &profile, [Some(&rom), None, None, None]).unwrap();
    let neutral = pinch64_core::ControllerState::default();
    for _ in 0..70 {
        session.run_field_with_controllers(neutral, [Some(neutral); 3]);
    }
    assert!(!owner.game_boy_unsaved(&session));
    owner.sync_closing(&session).unwrap();
    assert!(!save_of(&profile, &rom).exists());
}

#[test]
fn a_failed_write_blocks_and_is_retried() {
    let scratch = scratch("game-boy-retry");
    let game = counter_game(&scratch, 0);
    let rom = game_boy_rom(&scratch, "battery.gb", 0x03, 2);
    let profile = scratch.0.join("profile");
    let save = save_of(&profile, &rom);
    let (mut session, mut owner) =
        boot_transfer(&game, &profile, [Some(&rom), None, None, None]).unwrap();
    run_until(&mut session, |session| first_byte(session, 0) == 1);
    // Something that is not a file stands where the save goes.
    fs::create_dir_all(&save).unwrap();
    let failure = owner.sync(&session).unwrap_err();
    assert!(failure.blocks());
    assert_eq!(failure.status.other, 1 << GAME_BOY_SLOT);
    assert!(owner.game_boy_unsaved(&session));
    fs::remove_dir(&save).unwrap();
    owner.sync(&session).unwrap();
    assert_eq!(fs::read(&save).unwrap()[0], 1);
    assert!(!owner.game_boy_unsaved(&session));
}

#[test]
fn one_full_transfer_pak_does_not_delay_another_and_copy_rechecks_both() {
    let scratch = scratch("game-boy-full");
    let game = counter_game(&scratch, 2);
    let battery = game_boy_rom(&scratch, "battery.gb", 0x03, 2);
    let timer = game_boy_rom(&scratch, "timer.gb", 0x10, 2);
    let profile = scratch.0.join("profile");
    let roms = [Some(battery.as_path()), None, Some(timer.as_path()), None];
    let (mut session, mut owner) = boot_transfer(&game, &profile, roms).unwrap();
    run_until(&mut session, |session| first_byte(session, 2) == 1);

    // The failed first save reverted to its original bytes before retry.
    // Its status stays pending while the other port publishes changed RAM.
    let busy = &mut owner.game_boys[0].as_mut().unwrap().file;
    busy.retry_sync = true;
    busy.retry_at = Some(Instant::now() + Duration::from_secs(3600));
    let failure = owner.sync(&session).unwrap_err();
    assert!(failure.blocks());
    assert_eq!(failure.status.full, 1 << GAME_BOY_SLOT);
    assert!(!save_of(&profile, &battery).exists());
    assert_eq!(fs::read(save_of(&profile, &timer)).unwrap()[0], 1);

    owner.close_game_boys(&session).unwrap();
    assert_eq!(fs::read(save_of(&profile, &battery)).unwrap(), vec![0; RAM]);
}

#[test]
fn ending_by_copy_first_writes_each_game_boy_save_or_keeps_the_session() {
    let scratch = scratch("game-boy-close");
    let game = counter_game(&scratch, 0);
    let rom = game_boy_rom(&scratch, "timer.gb", 0x10, 2);
    let profile = scratch.0.join("profile");
    let save = save_of(&profile, &rom);
    let (mut session, mut owner) =
        boot_transfer(&game, &profile, [Some(&rom), None, None, None]).unwrap();
    run_until(&mut session, |session| first_byte(session, 0) == 1);
    fs::create_dir_all(&save).unwrap();
    let failure = owner.sync(&session).unwrap_err();
    assert!(failure.status.game_boy_failed(failure.conflicts));
    let failure = owner.close_game_boys(&session).unwrap_err();
    assert!(failure.status.game_boy_failed(failure.conflicts));
    assert!(owner.game_boy_unsaved(&session));

    // Once the save can be written, its RAM and timer are, and nothing is left.
    fs::remove_dir(&save).unwrap();
    owner.close_game_boys(&session).unwrap();
    assert!(!owner.game_boy_unsaved(&session));
    let written = fs::read(&save).unwrap();
    assert_eq!(written.len(), RAM + CLOCK_FOOTER_BYTES);
    assert_eq!(written[0], 1);

    // A file removed outside is written again; one replaced is a conflict.
    fs::remove_file(&save).unwrap();
    owner.close_game_boys(&session).unwrap();
    assert_eq!(fs::read(&save).unwrap()[..RAM], written[..RAM]);
    fs::write(&save, b"elsewhere").unwrap();
    let failure = owner.close_game_boys(&session).unwrap_err();
    assert_eq!(failure.conflicts, 1 << GAME_BOY_SLOT);
    assert!(failure.status.game_boy_failed(failure.conflicts));
    assert_eq!(fs::read(&save).unwrap(), b"elsewhere");
    // Only Game Boy slots count: here the game card's owner file.
    assert!(!WriteStatus::default().game_boy_failed(1 << 7));
}

#[test]
fn cheats_play_with_a_copy_of_the_game_boy_save() {
    let scratch = scratch("game-boy-cheats");
    let game = counter_game(&scratch, 0);
    let rom = game_boy_rom(&scratch, "timer.gb", 0x10, 2);
    let profile = scratch.0.join("profile");
    let apart = crate::progress::cheats::folder(&profile, open_image(&game).sha256());
    let home = SaveHome::with_cheats(&apart, &profile);
    let roms = [Some(rom.as_path()), None, None, None];
    let ordinary = save_of(&profile, &rom);
    fs::create_dir_all(ordinary.parent().unwrap()).unwrap();
    fs::write(&ordinary, b"short").unwrap();
    assert_eq!(
        boot_transfer_at(&game, home, roms).err(),
        Some(Problem::CheatCopy)
    );
    // RAM alone, as a cart reader writes it.
    let ram = vec![0x33; 0x2000];
    fs::write(&ordinary, &ram).unwrap();
    let (session, owner) = boot_transfer_at(&game, home, roms).unwrap();
    assert_eq!(first_byte(&session, 0), 0x33);
    assert_eq!(fs::read(save_of(&apart, &rom)).unwrap(), ram);
    assert_eq!(fs::read(&ordinary).unwrap(), ram);
    drop(owner);
    // Damage in the copy is not blamed on the ordinary folder.
    let own = save_of(&apart, &rom);
    let refused = || {
        assert_eq!(
            boot_transfer_at(&game, home, roms).err(),
            Some(Problem::CheatSaves)
        );
    };
    fs::write(&own, b"short").unwrap();
    refused();
    fs::remove_file(&own).unwrap();
    fs::create_dir(&own).unwrap();
    refused();
    fs::remove_dir(&own).unwrap();
    let backups = own.with_added_extension("previous");
    fs::create_dir(&backups).unwrap();
    fs::write(backups.join("1.sav"), &ram).unwrap();
    refused();
}

#[test]
fn remembered_cartridges_check_the_actual_rom_before_touching_either_save() {
    use std::io::Write;
    let scratch = scratch("remembered-transfer");
    let profile = scratch.0.join("profile");
    let game = counter_game(&scratch, 0);
    let other = counter_game(&scratch, 1);
    let raw = game_boy_rom(&scratch, "first.gb", 3, 2);
    let second = game_boy_rom(&scratch, "second.gb", 0x10, 2);
    let zip = scratch.0.join("first.zip");
    let pack = |rom: &Path| {
        let mut writer = zip::ZipWriter::new(fs::File::create(&zip).unwrap());
        writer
            .start_file("inside.gb", zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(&fs::read(rom).unwrap()).unwrap();
        writer.finish().unwrap();
    };
    pack(&raw);
    let save = save_of(&profile, &raw);
    fs::create_dir_all(save.parent().unwrap()).unwrap();
    fs::write(&save, vec![7; RAM]).unwrap();
    let (session, owner) = boot_transfer(
        &game,
        &profile,
        [Some(&zip), Some(&second), Some(Path::new("")), None],
    )
    .unwrap();
    let remembered = owner.transfers(&session);
    assert!(matches!(
        remembered[1],
        Some(Transfer::Cartridge { clock: true, .. })
    ));
    assert_eq!(remembered[2], Some(Transfer::Empty));
    assert!(matches!(
        boot_transfer(&other, &profile, [None, Some(&raw), None, None]),
        Err(Problem::GameBoyInUse)
    ));
    drop(owner);
    let paths = [Some(zip.clone()), Some(second.clone()), None, None];
    let open = || {
        Progress::boot(
            open_image(&game),
            &game,
            &profile,
            LaunchHardware::default(),
            [
                PakChoice::Transfer,
                PakChoice::Transfer,
                PakChoice::Transfer,
                PakChoice::NoPak,
            ],
            [None; PORTS],
            42,
            GameBoyInputs {
                paths: &paths,
                remembered: Some(&remembered),
            },
        )
    };
    let (mut session, mut owner) = open().unwrap();
    assert_eq!(first_byte(&session, 0), 7);
    assert_eq!(first_byte(&session, 1), 0);
    run_until(&mut session, |s| first_byte(s, 0) == 8);
    owner.sync_closing(&session).unwrap();
    drop(owner);
    assert_eq!(first_byte(&open().unwrap().0, 0), 8);
    fs::remove_file(&zip).unwrap();
    assert!(matches!(open(), Err(Problem::MissingGameBoy)));
    let mut bytes = fs::read(&raw).unwrap();
    bytes[0x7fff] ^= 1;
    fs::write(&raw, bytes).unwrap();
    pack(&raw);
    assert!(matches!(open(), Err(Problem::ChangedGameBoy)));
    assert_eq!(fs::read(save).unwrap()[0], 8);
    assert!(!save_of(&profile, &raw).exists());
}
