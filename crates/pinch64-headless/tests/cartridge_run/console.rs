// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

#[test]
fn no_game_id_needs_a_4k_eeprom_reply_to_start_video() {
    let scratch = Scratch::new("console-eeprom");
    // Skip the four controllers, ask channel 4 for status (one command
    // byte, three reply bytes). Byte 8 is the EEPROM capacity identifier.
    let mut frame = [0; 16];
    frame[1] = 0x0103_0000;
    frame[2] = 0x0000_fe00;
    frame[15] = 1;
    const REPLY: u32 = RDP_LIST + 64;
    let mut code = joybus_exchange(RDP_LIST, REPLY);
    code.extend([
        0x3c08_a000,               // uncached RDRAM
        0x9109_0000 | (REPLY + 8), // lbu t1, reply[8]
        0x340a_0080,               // t2 = 4 Kbit ID (16 Kbit gives 0xc0)
        0x152a_ffff,               // bne t1, t2, self
        0,
    ]);
    code.extend(video());
    code.extend(IDLE);
    let mut bytes = image(&code, &frame);
    bytes[0x3b..0x40].fill(0);
    let rom = scratch.file("anonymous.z64", &bytes);
    for engine in [&[][..], &["--fast"]] {
        for (chip, size, boots) in [
            ("auto", 0, false),
            ("eeprom16k", 2048, false),
            ("eeprom4k", 512, true),
        ] {
            let args = ["--fields", "1", "--save-chip", chip];
            let (output, report) = run_json(&rom, &[engine, &args].concat());
            assert!(output.status.success(), "{report}");
            assert_eq!(
                report["fields"][0]["outcome"],
                if boots { "field" } else { "no_field" }
            );
            assert_eq!(report["cartridge_sha256"], sha256_hex(&bytes));
            if size == 0 {
                assert!(report["save"].is_null());
                assert!(report.get("console").is_none());
            } else {
                assert_eq!(report["save"]["bytes"], size);
                assert_eq!(report["console"]["save_chip"], chip);
            }
        }
    }
}

#[test]
fn os_tv_type_gates_video_without_changing_the_header() {
    let scratch = Scratch::new("console-tv");
    for (destination, choice, expected) in
        [(b'P', "ntsc", 1u32), (b'E', "pal", 0), (b'E', "mpal", 2)]
    {
        // COMPAT IPL3 publishes osTvType at 0x80000300. The guest waits
        // forever on any other console, before its first VI write.
        let mut code = vec![
            0x3c08_8000,
            0x8d09_0300, // lw t1, 0x300(t0)
            0x340a_0000 | expected,
            0x152a_ffff,
            0,
        ];
        code.extend(video());
        code.extend(IDLE);
        let mut bytes = image(&code, &[]);
        bytes[0x3e] = destination;
        let rom = scratch.file(&format!("{choice}.z64"), &bytes);
        let args = ["--fields", "1", "--memory", "0x300:4"];
        let (_, auto) = run_json(&rom, &args);
        assert_eq!(auto["fields"][0]["outcome"], "no_field");
        for engine in [&[][..], &["--fast"]] {
            let (output, report) = run_json(&rom, &[engine, &args, &["--tv", choice]].concat());
            assert!(output.status.success(), "{report}");
            assert_eq!(report["fields"][0]["outcome"], "field");
            assert_eq!(
                report["memory"][0]["sha256"],
                sha256_hex(&expected.to_be_bytes())
            );
            assert_eq!(report["console"]["tv"], choice);
            assert_eq!(report["cartridge_sha256"], sha256_hex(&bytes));
        }
        assert_eq!(std::fs::read(rom).unwrap(), bytes);
    }
}

#[test]
fn movie_and_state_require_the_choices_even_when_auto_resolves_identically() {
    let scratch = Scratch::new("console-start");
    let mut bytes = image(&[video(), IDLE.to_vec()].concat(), &[]);
    bytes[0x3c..0x40].copy_from_slice(b"EDE\x10");
    let rom = scratch.file("declared.z64", &bytes);
    let movie = scratch.0.join("boot.movie");
    let state = scratch.0.join("boot.state");
    let choices = ["--save-chip", "eeprom4k", "--tv", "ntsc"];
    let record = ["--fields", "2", "--movie-out", movie.to_str().unwrap()];
    let (output, report) = run_json(&rom, &[&choices[..], &record].concat());
    assert!(output.status.success(), "{report}");
    let text = std::fs::read_to_string(&movie).unwrap();
    assert!(
        text.lines()
            .any(|line| line == "start boot console eeprom4k ntsc"),
        "{text}"
    );
    let planned = format!("1={}", state.display());
    let write = ["--fields", "2", "--state-out", &planned];
    let (output, report) = run_json(&rom, &[&choices[..], &write].concat());
    assert!(output.status.success(), "{report}");
    let replay = ["--movie", movie.to_str().unwrap()];
    let resume = ["--fields", "2", "--state", state.to_str().unwrap()];
    for (args, stage) in [(&replay[..], "input"), (&resume[..], "resume")] {
        let (output, report) = run_json(&rom, &[args, &choices].concat());
        assert!(output.status.success(), "{report}");
        for partial in [&choices[..2], &choices[2..]] {
            assert_startup_error(&rom, &[args, partial].concat(), stage);
        }
    }
}

#[test]
fn inspection_resolves_the_selected_board_without_rewriting_the_image() {
    let scratch = Scratch::new("console-inspect");
    let bytes = image(&IDLE, &[]);
    let path = scratch.file("inspect.z64", &bytes);
    let rom = path.to_str().unwrap();
    for (chip, device, size, model) in [
        ("eeprom4k", "eeprom", 512, None),
        ("eeprom16k", "eeprom", 2048, None),
        ("sram", "sram", 32768, None),
        ("banked-sram", "sram", 98304, None),
        ("linear-sram", "sram", 131072, None),
        ("flashram", "flashram", 131072, Some("matsushita_fallback")),
        ("flash-mx", "flashram", 131072, Some("mx29l1100")),
    ] {
        let output = pinch64(&[
            "cartridge",
            "inspect",
            "--format",
            "json",
            "--save-chip",
            chip,
            "--tv",
            "pal",
            rom,
        ]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["cartridge_sha256"], sha256_hex(&bytes));
        let hardware = &report["player_hardware"];
        assert_eq!(hardware["television"], "pal");
        assert_eq!(hardware["television_source"], "manual");
        let board = &hardware["save_board"];
        assert_eq!(board["source"], "manual");
        assert_eq!(board["device"], device);
        assert_eq!(board["bytes"], size);
        assert_eq!(board["flash_model"], serde_json::json!(model));
    }
    assert_eq!(std::fs::read(path).unwrap(), bytes);
}

#[test]
fn invalid_console_arguments_are_refused_before_loading() {
    for args in [
        &["--tv", "secam"][..],
        &["--save-chip", "eeprom"],
        &["--disk-drive", "--tv", "pal"],
        &["--disk-drive", "--save-chip", "sram"],
    ] {
        let output =
            pinch64(&[&["cartridge", "run", "--fields", "1", "missing.z64"], args].concat());
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
    }
}

#[test]
fn manual_save_files_bind_the_chip_even_at_equal_capacity() {
    let scratch = Scratch::new("console-save");
    let mut bytes = image(&[video(), IDLE.to_vec()].concat(), &[]);
    bytes[0x3c..0x40].copy_from_slice(b"EDE\x60");
    let rom = scratch.file("linear.z64", &bytes);
    let file = scratch.0.join("progress.sav");
    let path = file.to_str().unwrap();
    let write = ["--fields", "1", "--save-out", path];
    let read = ["--fields", "1", "--save", path];
    let chip = ["--save-chip", "flashram"];
    assert!(
        run_json(&rom, &[&write[..], &chip].concat())
            .0
            .status
            .success()
    );
    let saved = std::fs::read(&file).unwrap();
    assert!(
        run_json(&rom, &[&read[..], &chip, &["--tv", "pal"]].concat())
            .0
            .status
            .success()
    );
    for other in ["auto", "linear-sram", "flash-mx"] {
        let wrong = ["--save-chip", other];
        for flags in [&read, &write] {
            assert!(
                !run_json(&rom, &[&flags[..], &wrong].concat())
                    .0
                    .status
                    .success()
            );
            assert_eq!(std::fs::read(&file).unwrap(), saved);
        }
    }
}

#[test]
fn raw_manual_desktop_saves_cannot_be_used_as_auto_sram() {
    let scratch = Scratch::new("console-profile");
    let mut bytes = image(&[video(), IDLE.to_vec()].concat(), &[]);
    bytes[0x3c..0x40].copy_from_slice(b"EDE\x60");
    let rom = scratch.file("linear.z64", &bytes);
    let original = vec![0x42; 131072];
    for suffix in ["flashram", "cheats-flash-mx", "linear-sram"] {
        let file = scratch.file(&format!("{}-{suffix}.sav", sha256_hex(&bytes)), &original);
        for flag in ["--save", "--save-out"] {
            assert!(
                !run_json(&rom, &["--fields", "1", flag, file.to_str().unwrap()])
                    .0
                    .status
                    .success()
            );
            assert_eq!(std::fs::read(&file).unwrap(), original);
        }
    }
}

#[test]
fn manual_sram_cannot_be_mounted_as_a_controller_pak() {
    let scratch = Scratch::new("console-card");
    let bytes = image(&[video(), IDLE.to_vec()].concat(), &[]);
    let rom = scratch.file("card.z64", &bytes);
    let data = vec![0; 32768];
    let file = scratch.file(&format!("{}-cheats-sram.sav", sha256_hex(&bytes)), &data);
    let history = file.with_added_extension("previous");
    std::fs::create_dir(&history).unwrap();
    let retained = history.join(pinch64_host::previous_save_name(&data));
    std::fs::write(&retained, &data).unwrap();
    for path in [file, retained] {
        let (output, _) = run_json(
            &rom,
            &["--fields", "1", "--controller-pak", path.to_str().unwrap()],
        );
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("manual profile saves"));
        assert_eq!(std::fs::read(&path).unwrap(), data);
    }
}

#[test]
fn migration_rejects_manual_media_even_when_the_size_matches() {
    let scratch = Scratch::new("console-migrate");
    let mut bytes = image(&[video(), IDLE.to_vec()].concat(), &[]);
    bytes[0x3c..0x40].copy_from_slice(b"EDE\x60");
    let rom = scratch.file("linear.z64", &bytes);
    let digest = sha256_hex(&bytes);
    for (source, flag, suffix, size, prefix) in [
        ("source.sra", "--with-save", "flashram", 131072, ""),
        ("source.mpk", "--with-pak", "cheats-sram", 32768, "1="),
    ] {
        let input = scratch.file(source, &vec![0; size]);
        let original = vec![0x41; size];
        let file = scratch.file(&format!("{digest}-{suffix}.sav"), &original);
        let out = scratch.0.join(format!("back-{source}"));
        let output = pinch64(&[
            "cartridge",
            "migrate-save",
            "--profile",
            "project64",
            "--image",
            rom.to_str().unwrap(),
            flag,
            &format!("{prefix}{}", file.display()),
            "--write-back",
            out.to_str().unwrap(),
            input.to_str().unwrap(),
        ]);
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("manual profile saves"),
            "{output:?}"
        );
        assert!(!out.exists());
        assert_eq!(std::fs::read(&file).unwrap(), original);
    }
}
