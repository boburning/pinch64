// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::progress::cheats::folder;

struct Game {
    file: PathBuf,
    profile: PathBuf,
    /// Its progress folder for play with cheats.
    apart: PathBuf,
}

impl Game {
    fn new(root: &Scratch, save: u8) -> Self {
        let file = root.0.join("game.z64");
        fs::write(&file, cartridge_bytes(save)).unwrap();
        let profile = root.0.join("profile");
        let apart = folder(&profile, open_image(&file).sha256());
        Self {
            file,
            profile,
            apart,
        }
    }

    fn cheat(&self, paks: [PakChoice; PORTS]) -> Result<(CartridgeSession, Progress), Problem> {
        Progress::boot(
            open_image(&self.file),
            &self.file,
            SaveHome::with_cheats(&self.apart, &self.profile),
            LaunchHardware::default(),
            paks,
            [None; PORTS],
            42,
            &Default::default(),
        )
    }

    fn save(&self, home: &Path) -> PathBuf {
        SavePaths::cartridge(home, &open_image(&self.file)).data
    }
}

fn put(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

#[test]
fn cheats_play_on_a_copy_and_never_write_the_ordinary_files() {
    let root = scratch("cheat-copy");
    let game = Game::new(&root, 0x10);
    let (save, card) = (
        game.save(&game.profile),
        SavePaths::pak(&game.profile, 0).data,
    );
    put(&save, &[0x51; 512]);
    put(&card, &[0x7b; CONTROLLER_PAK_BYTES]);
    let (mut session, mut owner) = game.cheat(FIRST_PAK).unwrap();
    assert_eq!(session.save(), Some(&[0x51; 512][..]));
    assert_eq!(
        session.controller_pak(),
        Some(&[0x7b; CONTROLLER_PAK_BYTES])
    );
    // The ordinary game can still be open or start meanwhile.
    drop(
        boot(
            &game.file,
            &game.profile,
            LaunchHardware::default(),
            FIRST_PAK,
        )
        .unwrap(),
    );
    session.reset_with_save(vec![0x99; 512].into()).unwrap();
    owner.sync(&session).unwrap();
    assert_eq!(fs::read(&save).unwrap(), [0x51; 512]);
    let own = game.save(&game.apart);
    assert_eq!(fs::read(&own).unwrap(), [0x99; 512]);

    // A card inserted during play starts from the profile's too.
    put(
        &SavePaths::pak(&game.profile, 2).data,
        &[0x2c; CONTROLLER_PAK_BYTES],
    );
    assert_eq!(
        owner.change_pak(&mut session, 1, PakChoice::Controller, 2),
        PakResult::Inserted
    );
    let inserted = SavePaths::pak(&game.apart, 2).data;
    assert_eq!(fs::read(inserted).unwrap(), [0x2c; CONTROLLER_PAK_BYTES]);
    drop(owner);

    // Later ordinary play leaves what the game has with cheats.
    fs::write(&save, [0x52; 512]).unwrap();
    let (session, owner) = game.cheat(NO_PAKS).unwrap();
    assert_eq!(session.save(), Some(&[0x99; 512][..]));
    drop(owner);
    // A lost copy with backups is not replaced behind the player's back.
    put(
        &own.with_added_extension("previous").join("1.sav"),
        &[0x99; 512],
    );
    fs::remove_file(&own).unwrap();
    assert_eq!(
        game.cheat(NO_PAKS).err(),
        Some(Problem::MissingSaveWithHistory)
    );
    // Without the folder, the ordinary save is the start again.
    fs::remove_dir_all(&game.apart).unwrap();
    let (session, _) = game.cheat(NO_PAKS).unwrap();
    assert_eq!(session.save(), Some(&[0x52; 512][..]));
}

#[test]
fn a_new_game_starts_blank_with_cheats_and_keeps_that_apart() {
    let root = scratch("cheat-new");
    let game = Game::new(&root, 0x10);
    let (mut session, mut owner) = game.cheat(NO_PAKS).unwrap();
    session.reset_with_save(vec![0x99; 512].into()).unwrap();
    owner.sync(&session).unwrap();
    assert_eq!(fs::read(game.save(&game.apart)).unwrap(), [0x99; 512]);
    assert!(!game.save(&game.profile).exists());
}

#[test]
fn an_ordinary_file_that_can_not_be_used_is_not_copied() {
    let root = scratch("cheat-refuse");
    let game = Game::new(&root, 0x10);
    let save = game.save(&game.profile);
    let own = game.save(&game.apart);
    for length in [511, 513] {
        put(&save, &vec![0x51; length]);
        assert_eq!(game.cheat(NO_PAKS).err(), Some(Problem::CheatCopy));
        assert!(!own.exists());
    }
    // Only its backups are left. A blank start would hide that.
    fs::remove_file(&save).unwrap();
    put(
        &save.with_added_extension("previous").join("1.sav"),
        &[0x51; 512],
    );
    assert_eq!(game.cheat(NO_PAKS).err(), Some(Problem::CheatCopy));
    put(&save, &[0x51; 512]);
    put(&SavePaths::pak(&game.profile, 0).data, b"short");
    assert_eq!(game.cheat(FIRST_PAK).err(), Some(Problem::CheatCopy));
    assert!(!SavePaths::pak(&game.apart, 0).data.exists());

    // Progress for a game whose save hardware is not recognized.
    let plain = scratch("cheat-unmatched");
    let game = Game::new(&plain, 0);
    put(&game.save(&game.profile), &[0x51; 512]);
    assert_eq!(game.cheat(NO_PAKS).err(), Some(Problem::CheatCopy));
}

#[test]
fn the_game_card_and_its_binding_are_copied_together() {
    let root = scratch("cheat-card");
    let game = Game::new(&root, 0);
    let auto = [
        PakChoice::GameCard,
        PakChoice::NoPak,
        PakChoice::NoPak,
        PakChoice::NoPak,
    ];
    let card = |home: &Path| SavePaths::game_card(home, &open_image(&game.file)).data;
    let ordinary = card(&game.profile);
    drop(boot(&game.file, &game.profile, LaunchHardware::default(), auto).unwrap());
    let bytes = fs::read(&ordinary).unwrap();
    let (session, owner) = game.cheat(auto).unwrap();
    assert_eq!(session.controller_pak().unwrap().as_slice(), bytes);
    assert!(owner.game_card_available());
    drop(owner);
    // An earlier start stopped between the two files.
    let binding = card(&game.apart).with_extension("owner");
    fs::remove_file(&binding).unwrap();
    drop(game.cheat(auto).unwrap());
    // By now the ordinary card is another one. The fault is in the copy.
    fs::remove_file(&binding).unwrap();
    let mut other = bytes.clone();
    other[0x20] ^= 1;
    put(&card(&game.apart), &other);
    assert_eq!(game.cheat(auto).err(), Some(Problem::GameCardUnavailable));
    fs::remove_dir_all(&game.apart).unwrap();
    // A binding without its card is refused as in ordinary play.
    fs::remove_file(&ordinary).unwrap();
    assert_eq!(game.cheat(auto).err(), Some(Problem::CheatCopy));
    assert!(!card(&game.apart).exists());
    // So is a card without its binding.
    fs::write(&ordinary, &bytes).unwrap();
    fs::remove_file(ordinary.with_extension("owner")).unwrap();
    assert_eq!(game.cheat(auto).err(), Some(Problem::CheatCopy));
    assert!(!card(&game.apart).exists());
}

#[test]
fn a_cartridge_clock_starts_from_the_ordinary_one() {
    let root = scratch("cheat-clock");
    let (file, _) = clock_game(&root);
    let profile = root.0.join("profile");
    let apart = folder(&profile, open_image(&file).sha256());
    let cheat = || {
        Progress::boot(
            open_image(&file),
            &file,
            SaveHome::with_cheats(&apart, &profile),
            LaunchHardware::default(),
            NO_PAKS,
            [None; PORTS],
            42,
            &Default::default(),
        )
        .unwrap()
    };
    let (session, mut owner) = boot(&file, &profile, LaunchHardware::default(), NO_PAKS).unwrap();
    owner.sync(&session).unwrap();
    drop(owner);
    let ordinary = clock_path(&profile, &file);
    let bytes = fs::read(&ordinary).unwrap();
    drop(cheat());
    let own = clock_path(&apart, &file);
    assert_eq!(fs::read(&own).unwrap(), bytes);
    // Ordinary play ignores a clock file of another length. So does this.
    fs::remove_file(&own).unwrap();
    fs::write(&ordinary, b"short").unwrap();
    drop(cheat());
    assert!(!own.exists());
    assert_eq!(fs::read(&ordinary).unwrap(), b"short");
}

#[test]
fn a_second_start_leaves_the_files_of_the_open_one_alone() {
    let root = scratch("cheat-twice");
    let game = Game::new(&root, 0x10);
    // Neither file exists yet when the first session opens.
    let (mut session, mut owner) = game.cheat(FIRST_PAK).unwrap();
    let ordinary = game.save(&game.profile);
    let card = |home: &Path| SavePaths::pak(home, 0).data;
    put(&ordinary, &[0x51; 512]);
    put(&card(&game.profile), &[0x7b; CONTROLLER_PAK_BYTES]);
    assert_eq!(game.cheat(NO_PAKS).err(), Some(Problem::GameInUse));
    assert!(!game.save(&game.apart).exists());
    session.reset_with_save(vec![0x99; 512].into()).unwrap();
    owner.sync(&session).unwrap();
    assert_eq!(fs::read(game.save(&game.apart)).unwrap(), [0x99; 512]);
    assert_eq!(fs::read(&ordinary).unwrap(), [0x51; 512]);

    // The same card, inserted while another session has it.
    let plain = root.0.join("plain.z64");
    fs::write(&plain, cartridge_bytes(0)).unwrap();
    let game = Game {
        file: plain,
        profile: game.profile.clone(),
        apart: game.apart.clone(),
    };
    let (mut session, mut owner) = game.cheat(NO_PAKS).unwrap();
    assert_eq!(
        owner.change_pak(&mut session, 0, PakChoice::Controller, 0),
        PakResult::Locked
    );
    assert!(!card(&game.apart).exists());
}
