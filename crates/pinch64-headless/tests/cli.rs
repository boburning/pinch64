// SPDX-License-Identifier: GPL-3.0-or-later

use sha2::{Digest, Sha256};
use std::process::Command;

#[test]
fn reports_version_and_rejects_unsupported_input() {
    let binary = env!("CARGO_BIN_EXE_pinch64");
    let version = Command::new(binary).arg("--version").output().unwrap();
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8(version.stdout).unwrap(),
        format!("pinch64 {}\n", env!("CARGO_PKG_VERSION"))
    );

    let rejected = Command::new(binary).arg("diagnostic").output().unwrap();
    assert_eq!(rejected.status.code(), Some(2));
    assert!(rejected.stdout.is_empty());
    assert!(
        String::from_utf8(rejected.stderr)
            .unwrap()
            .contains("--help")
    );
}

fn inspection_image() -> Vec<u8> {
    // Authored raw header, IPL3-sized zeroed area, and asymmetric bytes
    // straddling the boot-code boundary. The code bytes are never executed.
    let mut image = vec![0; 0x1004];
    image[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    image[8..12].copy_from_slice(&[0x80, 0, 4, 0]);
    image[0x3b..0x40].copy_from_slice(b"NZTE\x07");
    image[0xffc..].copy_from_slice(&[0x11, 0x22, 0x33, 0x44, 0xab, 0xcd, 0xef, 1]);
    image
}

#[test]
fn cartridge_inspection_normalizes_dump_order_and_identifies_revision() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("cartridge-inspection");
    std::fs::create_dir_all(&dir).unwrap();
    let mut image = inspection_image();

    let binary = env!("CARGO_BIN_EXE_pinch64");
    let inspect = |name: &str, bytes: &[u8]| {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        let output = Command::new(binary)
            .args(["cartridge", "inspect"])
            .arg(&path)
            .output()
            .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        output
    };
    for (name, unit) in [("image.z64", 1), ("image.v64", 2), ("image.n64", 4)] {
        let mut dump = image.clone();
        for bytes in dump.chunks_exact_mut(unit) {
            bytes.reverse();
        }
        let result = inspect(name, &dump);
        assert!(result.status.success(), "{:?}", result);
        let text = String::from_utf8(result.stdout).unwrap();
        assert_eq!(
            text,
            concat!(
                "Bytes 4100\n",
                "SHA-256 332a055b0ae49ffe12afc09f5f70e4410ca679ca173a7906ed900c9669585cb1\n",
                "Header entry 0x80000400\n",
                "Game code 4e5a5445\n",
                "Version 7\n",
                "IPL2 checksum (CIC 6102/7101) 1636fed6ff8c (mismatch)\n",
                "CIC unrecognized\n",
                "Television NTSC (default)\n",
                "Cartridge save board unresolved\n",
                "Joybus clock none selected\n",
                "Player default Expansion Pak auto, unspecified, 8 MiB RDRAM\n",
            )
        );
        let explicit = Command::new(binary)
            .args(["cartridge", "inspect", "--format", "text"])
            .arg(dir.join(name))
            .output()
            .unwrap();
        assert!(explicit.status.success());
        assert_eq!(explicit.stdout, text.as_bytes());
        assert!(explicit.stderr.is_empty());
    }

    // Inspection works before authentication, even on this invalid IPL3.
    // A board inferred from a retail ID does not identify an exact revision.
    for (header, television, board, clock, memory) in [
        (
            b"NMQP\0",
            "PAL (header destination)",
            "FlashRAM, 131072 bytes (header hint), Matsushita fallback",
            "none selected",
            "unspecified, 8 MiB",
        ),
        (
            b"NAFJ\0",
            "NTSC (default)",
            "FlashRAM, 131072 bytes (header hint), MX29L1100",
            "selected by header",
            "unspecified, 8 MiB",
        ),
        (
            b"NEDP\x1f",
            "NTSC (region-free ED declaration)",
            "EEPROM, 512 bytes (homebrew declaration), timed writes",
            "selected by header",
            "declared required, 8 MiB",
        ),
        (
            b"NEDP\x54",
            "PAL (header destination)",
            "FlashRAM, 131072 bytes (homebrew declaration), Matsushita fallback",
            "none selected",
            "declared unused, 4 MiB",
        ),
    ] {
        let mut other = image.clone();
        other[0x3b..0x40].copy_from_slice(header);
        let result = inspect("other.z64", &other);
        assert!(result.status.success());
        let text = String::from_utf8(result.stdout).unwrap();
        assert!(text.contains("CIC unrecognized\n"));
        assert!(text.contains(&format!("Television {television}\n")));
        assert!(text.contains(&format!("Cartridge save board {board}\n")));
        assert!(text.contains(&format!("Joybus clock {clock}\n")));
        assert!(text.contains(&format!(
            "Player default Expansion Pak auto, {memory} RDRAM\n"
        )));
    }

    image[0x3f] = 8;
    let revised = inspect("revision.rom", &image);
    assert!(revised.status.success());
    let text = String::from_utf8(revised.stdout).unwrap();
    assert!(text.contains("Version 8\n"));
    assert!(text.contains("494f35f1311a2b19467fd2f94012a27d567dda1d61f8e27e24ccc937688e3ae2"));

    // A changed header or payload outside the IPL3 window preserves the
    // bootcode checksum. The first and last bytes inside the window affect it.
    for (name, position, expected) in [
        ("header.rom", 0x20, "1636fed6ff8c"),
        ("payload.rom", 0x1000, "1636fed6ff8c"),
        ("first-ipl3-byte.rom", 0x40, "c868c42d4a70"),
        ("last-ipl3-byte.rom", 0xfff, "790a24642c16"),
    ] {
        let mut changed = image.clone();
        changed[position] ^= 1;
        let result = inspect(name, &changed);
        assert!(result.status.success());
        assert!(String::from_utf8(result.stdout).unwrap().contains(&format!(
            "IPL2 checksum (CIC 6102/7101) {expected} (mismatch)\n"
        )));
    }

    let mut halfword_dump = image[..0x1002].to_vec();
    for pair in halfword_dump.as_chunks_mut::<2>().0 {
        pair.swap(0, 1);
    }
    let complete_pair = inspect("complete-pair.v64", &halfword_dump);
    assert!(complete_pair.status.success());
    assert!(String::from_utf8_lossy(&complete_pair.stdout).contains("Bytes 4098\n"));
    let incomplete_pair = inspect("incomplete-pair.v64", &halfword_dump[..0x1001]);
    assert_eq!(incomplete_pair.status.code(), Some(1));
    assert!(incomplete_pair.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&incomplete_pair.stderr).contains("incomplete byte-order unit")
    );

    let truncated = inspect("truncated.rom", &image[..0xfff]);
    assert_eq!(truncated.status.code(), Some(1));
    assert!(truncated.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&truncated.stderr).contains("incomplete cartridge header or IPL3")
    );

    image[..4].copy_from_slice(&[0x40, 0x12, 0x37, 0x80]);
    let partial = inspect("partial-word.rom", &image[..0x1003]);
    assert_eq!(partial.status.code(), Some(1));
    assert!(partial.stdout.is_empty());
    assert!(String::from_utf8_lossy(&partial.stderr).contains("incomplete byte-order unit"));

    image[0] = 0;
    let unknown = inspect("unknown.rom", &image);
    assert_eq!(unknown.status.code(), Some(1));
    assert!(unknown.stdout.is_empty());
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("unrecognized cartridge signature"));
}

#[test]
fn cartridge_inspection_json_normalizes_identity_and_keeps_unknowns_explicit() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("cartridge-inspection-json");
    std::fs::create_dir_all(&dir).unwrap();
    let image = inspection_image();
    for (name, unit) in [("image.z64", 1), ("image.v64", 2), ("image.n64", 4)] {
        let mut dump = image.clone();
        for bytes in dump.chunks_exact_mut(unit) {
            bytes.reverse();
        }
        let path = dir.join(name);
        std::fs::write(&path, &dump).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_pinch64"))
            .args(["cartridge", "inspect", "--format", "json"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), dump);
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        // The public fixture's independently specified header and frozen digest
        // are the same for all three byte orders. Invalid IPL3 is inspectable.
        assert_eq!(
            report,
            serde_json::json!({
                "format": "pinch64-cartridge-inspect",
                "version": 1,
                "outcome": "inspected",
                "bytes": 4100,
                "cartridge_sha256": "332a055b0ae49ffe12afc09f5f70e4410ca679ca173a7906ed900c9669585cb1",
                "header_entry": "0x80000400",
                "game_code": "4e5a5445",
                "rom_version": 7,
                "ipl2_checksum_6102": "1636fed6ff8c",
                "ipl2_matches_6102": false,
                "cic": null,
                "player_hardware": {
                    "television": "ntsc",
                    "television_source": "default",
                    "save_board": null,
                    "joybus_clock": false,
                    "expansion_pak": true,
                    "expansion_use": "unspecified",
                    "rdram_bytes": 8388608,
                },
            })
        );
    }
}

#[test]
fn cartridge_inspection_json_reports_hardware_declarations_and_header_hints() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("cartridge-inspection-hardware-json");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("authored.z64");
    // These authored header declarations/hints already have independent text
    // expectations above. An unknown CIC must not turn a hint into verification.
    for (header, expected) in [
        (
            b"NZTB\0",
            serde_json::json!({
                "television": "mpal", "television_source": "header_destination",
                "save_board": null, "joybus_clock": false, "expansion_pak": true,
                "expansion_use": "unspecified", "rdram_bytes": 8388608,
            }),
        ),
        (
            b"NMQP\0",
            serde_json::json!({
                "television": "pal", "television_source": "header_destination",
                "save_board": {"device": "flashram", "bytes": 131072, "source": "header_hint",
                    "flash_model": "matsushita_fallback", "eeprom_mode": null},
                "joybus_clock": false, "expansion_pak": true,
                "expansion_use": "unspecified", "rdram_bytes": 8388608,
            }),
        ),
        (
            b"NAFJ\0",
            serde_json::json!({
                "television": "ntsc", "television_source": "default",
                "save_board": {"device": "flashram", "bytes": 131072, "source": "header_hint",
                    "flash_model": "mx29l1100", "eeprom_mode": null},
                "joybus_clock": true, "expansion_pak": true,
                "expansion_use": "unspecified", "rdram_bytes": 8388608,
            }),
        ),
        (
            b"NEDP\x1f",
            serde_json::json!({
                "television": "ntsc", "television_source": "region_free_declaration",
                "save_board": {"device": "eeprom", "bytes": 512, "source": "homebrew_declaration",
                    "flash_model": null, "eeprom_mode": "timed"},
                "joybus_clock": true, "expansion_pak": true,
                "expansion_use": "declared_required", "rdram_bytes": 8388608,
            }),
        ),
        (
            b"NEDP\x54",
            serde_json::json!({
                "television": "pal", "television_source": "header_destination",
                "save_board": {"device": "flashram", "bytes": 131072, "source": "homebrew_declaration",
                    "flash_model": "matsushita_fallback", "eeprom_mode": null},
                "joybus_clock": false, "expansion_pak": false,
                "expansion_use": "declared_unused", "rdram_bytes": 4194304,
            }),
        ),
    ] {
        let mut image = inspection_image();
        image[0x3b..0x40].copy_from_slice(header);
        std::fs::write(&path, &image).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_pinch64"))
            .args(["cartridge", "inspect", "--format", "json"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), image);
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["player_hardware"], expected);
        assert_eq!(report["cic"], serde_json::Value::Null);
        assert_eq!(report["outcome"], "inspected");
    }
}

#[test]
fn cartridge_inspection_json_reports_read_and_decode_failures_without_paths() {
    let dir =
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("cartridge-inspection-errors-json");
    std::fs::create_dir_all(&dir).unwrap();
    let image = inspection_image();
    let mut unrecognized = image.clone();
    unrecognized[0] = 0;
    let mut swapped = image.clone();
    for pair in swapped.as_chunks_mut::<2>().0 {
        pair.swap(0, 1);
    }
    for (name, input, stage) in [
        ("missing.z64", None, "read_image"),
        ("truncated.z64", Some(&image[..0xfff]), "boot"),
        ("unknown.z64", Some(unrecognized.as_slice()), "boot"),
        ("incomplete.v64", Some(&swapped[..0x1001]), "boot"),
    ] {
        let path = dir.join(name);
        if let Some(input) = input {
            std::fs::write(&path, input).unwrap();
        } else {
            assert!(!path.exists());
        }
        let mut command = Command::new(env!("CARGO_BIN_EXE_pinch64"));
        command.args(["cartridge", "inspect"]).arg(&path);
        let text = command.output().unwrap();
        let json = command.args(["--format", "json"]).output().unwrap();
        assert_eq!(text.status.code(), Some(1));
        assert_eq!(json.status.code(), Some(1));
        assert!(text.stdout.is_empty());
        assert_eq!(json.stderr, text.stderr);
        assert!(!json.stderr.is_empty());
        let report: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
        assert_eq!(
            report,
            serde_json::json!({
                "format": "pinch64-cartridge-startup", "version": 1,
                "outcome": "error", "stage": stage, "requests_attempted": 0,
            })
        );
        if let Some(input) = input {
            assert_eq!(std::fs::read(&path).unwrap(), input);
        } else {
            assert!(!path.exists());
        }
    }
}

#[test]
fn cartridge_boot_runs_the_normalized_libdragon_ipl3_to_the_requested_pc() {
    let fixture = include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("cartridge-boot");
    std::fs::create_dir_all(&dir).unwrap();
    let mut previous = None;
    for (name, unit) in [("image.z64", 1), ("image.v64", 2), ("image.n64", 4)] {
        let mut dump = *fixture;
        for bytes in dump.chunks_exact_mut(unit) {
            bytes.reverse();
        }
        let path = dir.join(name);
        std::fs::write(&path, dump).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_pinch64"))
            .args(["cartridge", "boot"])
            .arg(&path)
            .args([
                "--instruction-budget",
                "4000",
                "--stop-at",
                "0xffffffff_a40003b0",
                "--format",
                "json",
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output);
        assert_eq!(std::fs::read(&path).unwrap(), dump);
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        // The pinned libdragon fixture enters SP DMEM and reaches its first
        // SP_DMA_BUSY poll after the cold RI and MI callback initialization.
        assert_eq!(report["pc"], "0xFFFFFFFFA40003B0");
        assert_eq!(report["retired"], 2404);
        assert_eq!(report["stop_reason"], "reached_pc");
        assert_eq!(
            report["cartridge_sha256"],
            "f522db2e31a701f82597f399e76d55c9487760d015aff9d90176b463ae39a068"
        );
        assert_eq!(report["state_digest"].as_str().unwrap().len(), 64);
        if unit == 1 {
            let output = Command::new(env!("CARGO_BIN_EXE_pinch64"))
                .args(["cartridge", "boot"])
                .arg(&path)
                .args([
                    "--instruction-budget",
                    "4000",
                    "--stop-at",
                    "0xffffffff_a40003b0",
                    "--format",
                    "json",
                    "--engine",
                    "integer-ir",
                ])
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            let mut mixed: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            let execution = mixed.as_object_mut().unwrap().remove("execution").unwrap();
            assert_eq!(execution["engine"], "integer-ir");
            let ir = execution["ir_retired"].as_u64().unwrap();
            let reference = execution["reference_retired"].as_u64().unwrap();
            assert_eq!((ir, reference), (2404, 0));
            assert_eq!(mixed, report);
        }
        if let Some(expected) = previous.replace(report.clone()) {
            assert_eq!(report, expected);
        }
    }
}

#[test]
fn cartridge_boot_distinguishes_a_requested_stop_from_budget() {
    let fixture = include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("cartridge-boot-bounds");
    std::fs::create_dir_all(&dir).unwrap();
    let image = dir.join("valid.z64");
    std::fs::write(&image, fixture).unwrap();
    let missing_budget = Command::new(env!("CARGO_BIN_EXE_pinch64"))
        .args(["cartridge", "boot"])
        .arg(&image)
        .output()
        .unwrap();
    assert_eq!(missing_budget.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&missing_budget.stderr).contains("--instruction-budget"));
    for stop in [None, Some("0xFFFFFFFFA40003B0")] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pinch64"));
        command.args(["cartridge", "boot"]).arg(&image).args([
            "--instruction-budget",
            "0",
            "--format",
            "json",
        ]);
        if let Some(pc) = stop {
            command.args(["--stop-at", pc]);
        }
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(i32::from(stop.is_some())));
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["pc"], "0xFFFFFFFFA4000040");
        assert_eq!(report["retired"], 0);
        assert_eq!(report["stop_reason"], "budget_exhausted");
    }
}

#[test]
fn cartridge_boot_reports_startup_failures_before_any_guest_request() {
    let fixture = include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("cartridge-boot-startup");
    std::fs::create_dir_all(&dir).unwrap();
    let image = dir.join("valid.z64");
    std::fs::write(&image, fixture).unwrap();

    let mut bad = *fixture;
    bad[0x40] ^= 1;
    let invalid = dir.join("bad-ipl3.z64");
    std::fs::write(&invalid, bad).unwrap();
    let truncated = dir.join("truncated.z64");
    std::fs::write(&truncated, &fixture[..4]).unwrap();
    let missing = dir.join("missing.z64");
    let card = dir.join("card.img");
    std::fs::write(&card, [0xa5; 512]).unwrap();
    let bad_card = dir.join("bad-card.img");
    std::fs::write(&bad_card, [0xa5]).unwrap();
    let new_output = dir.join("new.img");
    let existing_output = dir.join("existing.img");
    let existing_bytes = b"preserve this SD export";
    std::fs::write(&existing_output, existing_bytes).unwrap();

    #[cfg(unix)]
    let dangling = {
        let link = dir.join("dangling.img");
        if link.symlink_metadata().is_err() {
            std::os::unix::fs::symlink(&new_output, &link).unwrap();
        }
        link
    };
    for (stage, rom, input, destination, error_path, diagnostic) in [
        (
            "read_image",
            &missing,
            &card,
            &new_output,
            &missing,
            "cannot read cartridge image",
        ),
        (
            "boot",
            &truncated,
            &card,
            &new_output,
            &truncated,
            "incomplete cartridge header or IPL3",
        ),
        (
            "boot",
            &invalid,
            &card,
            &new_output,
            &invalid,
            "IPL2 checksum matches no accepted CIC; CIC 6102/7101 IPL2 checksum mismatch",
        ),
        (
            "read_image",
            &image,
            &bad_card,
            &new_output,
            &bad_card,
            "not a whole number of 512-byte sectors",
        ),
        (
            "output_paths",
            &image,
            &card,
            &card,
            &card,
            "is the input image",
        ),
        #[cfg(unix)]
        (
            "output_paths",
            &image,
            &card,
            &dangling,
            &dangling,
            "already exists",
        ),
        (
            "output_paths",
            &image,
            &card,
            &existing_output,
            &existing_output,
            "already exists",
        ),
    ] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pinch64"));
        command
            .args(["cartridge", "boot"])
            .arg(rom)
            .args(["--instruction-budget", "4000", "--sd-card"])
            .arg(input)
            .arg("--sd-card-out")
            .arg(destination);
        let text = command.output().unwrap();
        let json = command.args(["--format", "json"]).output().unwrap();
        assert_eq!(text.status.code(), Some(1), "{error_path:?}");
        assert_eq!(json.status.code(), Some(1), "{error_path:?}");
        assert!(text.stdout.is_empty(), "{error_path:?}");
        assert_eq!(json.stderr, text.stderr, "{error_path:?}");
        let stderr = String::from_utf8_lossy(&json.stderr);
        assert!(stderr.contains(diagnostic), "{stderr}");
        assert!(
            stderr.contains(error_path.to_string_lossy().as_ref()),
            "{stderr}"
        );
        let report: serde_json::Value = serde_json::from_slice(&json.stdout)
            .unwrap_or_else(|error| panic!("{stage}: {error}\n{stderr}"));
        assert_eq!(
            report,
            serde_json::json!({
                "format": "pinch64-cartridge-startup",
                "version": 1,
                "outcome": "error",
                "stage": stage,
                "requests_attempted": 0,
            }),
            "{error_path:?}"
        );
        assert!(!new_output.exists(), "{error_path:?}");
        assert_eq!(std::fs::read(&card).unwrap(), [0xa5; 512]);
        #[cfg(unix)]
        assert_eq!(std::fs::read_link(&dangling).unwrap(), new_output);
        assert_eq!(std::fs::read(&existing_output).unwrap(), existing_bytes);
    }
}

#[test]
fn cartridge_inspection_names_the_authenticating_cic() {
    let fixture = include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("cartridge-cic");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("libdragon.z64");
    std::fs::write(&path, fixture).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_pinch64"))
        .args(["cartridge", "inspect"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("IPL2 checksum (CIC 6102/7101) a536c0f1d859 (match)\nCIC 6102/7101\n"));
}

/// The production libdragon IPL3 followed by one authored ELF segment at
/// 0x80002400 whose entry skips a leading BREAK.
fn production_ipl3_rom(payload: &[u32]) -> Vec<u8> {
    let header = [
        0x7f45_4c46u32,
        0x0102_0100, // ELF32, big-endian, version 1
        0,
        0,
        0x0002_0008, // executable for MIPS
        1,
        0x8000_2404, // entry
        52,          // program header offset
        0,
        0x2000_0000, // MIPS III
        0x0034_0020, // ELF header size 52, program header entry size 32
        0x0001_0000, // one program header
        0,
    ];
    let bytes = size_of_val(payload) as u32;
    let program_header = [
        1u32,
        0x100,
        0x8000_2400,
        0x8000_2400,
        bytes,
        bytes,
        5,
        0x100,
    ];
    let mut elf: Vec<_> = header
        .into_iter()
        .chain(program_header)
        .flat_map(u32::to_be_bytes)
        .collect();
    elf.resize(0x100, 0);
    elf.extend(payload.iter().copied().flat_map(u32::to_be_bytes));
    let mut rom =
        include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-prod.z64").to_vec();
    rom.resize(rom.len().next_multiple_of(256), 0);
    rom.extend_from_slice(&elf);
    rom
}

#[test]
fn cartridge_boot_reports_is_viewer_text_and_stops_once_it_appears() {
    let payload = [
        0x0000_000du32, // BREAK if execution starts at the segment base
        0x3c08_b3ff,    // lui t0, $b3ff
        0x3c09_6869,    // lui t1, "hi"
        0x3529_0a00,    // ori t1, t1, "\n\0"
        0xad09_0020,    // sw t1, $20(t0)
        0x3c0b_a460,    // lui t3, $a460 (PI)
        0x8d6a_0010,    // lw t2, $10(t3): PI_STATUS
        0x314a_0003,    // andi t2, t2, 3
        0x1540_fffd,    // bnez t2, the PI_STATUS load
        0,
        0x240c_0003, // addiu t4, zero, 3
        0xad0c_0014, // sw t4, $14(t0): send three bytes
        0x1000_ffff, // b .
        0,
    ];
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("cartridge-is-viewer");
    std::fs::create_dir_all(&dir).unwrap();
    let image = dir.join("hi.z64");
    std::fs::write(&image, production_ipl3_rom(&payload)).unwrap();
    let boot = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_pinch64"))
            .args(["cartridge", "boot"])
            .arg(&image)
            .args(["--instruction-budget", "2500000", "--format", "json"])
            .args(extra)
            .output()
            .unwrap()
    };

    let found = boot(&["--is-viewer", "--until-output", "hi\n"]);
    assert!(found.status.success(), "{found:?}");
    let report: serde_json::Value = serde_json::from_slice(&found.stdout).unwrap();
    assert_eq!(report["is_viewer"]["output"], "hi\n");
    assert_eq!(report["is_viewer"]["dropped"], 0);
    assert_eq!(report["is_viewer"]["output_found"], true);
    assert_eq!(report["stop_reason"], "budget_exhausted");
    let retired = report["retired"].as_u64().unwrap();
    assert!(
        retired < 2_500_000,
        "stopped at the first slice with the text"
    );

    let missing = boot(&["--is-viewer", "--until-output", "bye"]);
    assert_eq!(missing.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_slice(&missing.stdout).unwrap();
    assert_eq!(report["is_viewer"]["output"], "hi\n");
    assert_eq!(report["is_viewer"]["output_found"], false);
    assert_eq!(report["retired"], 2_500_000);

    let plain = boot(&[]);
    assert!(plain.status.success(), "{plain:?}");
    let report: serde_json::Value = serde_json::from_slice(&plain.stdout).unwrap();
    assert!(report.get("is_viewer").is_none());
    assert_eq!(report["retired"], 2_500_000);
}

/// Store `value` at `offset` from register `base` through the PI, then
/// wait for PI_STATUS (t3 holds 0xA4600000) to report the bus idle.
fn pi_store(words: &mut Vec<u32>, value: u32, offset: u16, base: u32) {
    words.extend([
        0x3c09_0000 | (value >> 16),                    // lui t1, value upper
        0x3529_0000 | (value & 0xffff),                 // ori t1, t1, value lower
        0xac09_0000 | (base << 21) | u32::from(offset), // sw t1, offset(base)
        0x8d6a_0010,                                    // lw t2, $10(t3): PI_STATUS
        0x314a_0003,                                    // andi t2, t2, 3
        0x1540_fffd,                                    // bnez t2, the PI_STATUS load
        0,
    ]);
}

fn check_is_viewer_marker_continuity(command: &str, limit: [&str; 2]) {
    const VIEWER: u32 = 8; // t0
    let mut payload = vec![
        0x0000_000d, // BREAK if execution starts at the segment base
        0x3c08_b3ff, // lui t0, $b3ff: IS-Viewer registers
        0x3c0b_a460, // lui t3, $a460 (PI)
    ];
    // Sixteen full sends leave 512 bytes in the 1 MiB pending capture.
    for _ in 0..16 {
        pi_store(&mut payload, 0xffe0, 0x14, VIEWER);
    }
    // A is the 512th byte of this send; the following X is dropped.
    pi_store(&mut payload, u32::from(b'A'), 0x21c, VIEWER);
    pi_store(&mut payload, u32::from_be_bytes(*b"X\0\0\0"), 0x220, VIEWER);
    pi_store(&mut payload, 513, 0x14, VIEWER);

    // Retire over two million instructions between sends so each is drained
    // separately both in boot's instruction slices and in run's fields.
    for byte in *b"BC" {
        payload.extend([
            0x3c0c_0010, // lui t4, $10
            0x1580_ffff, // bnez t4, this branch
            0x258c_ffff, // addiu t4, t4, -1 (delay slot)
        ]);
        pi_store(&mut payload, u32::from(byte) << 24, 0x20, VIEWER);
        pi_store(&mut payload, 1, 0x14, VIEWER);
    }
    payload.extend([0x1000_ffff, 0]); // b .
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("cartridge-is-viewer");
    std::fs::create_dir_all(&dir).unwrap();
    let image = dir.join(format!("gap-{command}.z64"));
    std::fs::write(&image, production_ipl3_rom(&payload)).unwrap();

    // The guest sends AXBC. The capture still ends in ABC, but only BC is
    // contiguous in the stream, even though B and C arrive in separate drains.
    for (marker, expected) in [("BC", true), ("AB", false)] {
        let output = Command::new(env!("CARGO_BIN_EXE_pinch64"))
            .args(["cartridge", command])
            .arg(&image)
            .args(limit)
            .args(["--format", "json", "--is-viewer", "--until-output", marker])
            .output()
            .unwrap();
        let report: serde_json::Value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("{error}: {}", String::from_utf8_lossy(&output.stderr)));
        let viewer = &report["is_viewer"];
        assert_eq!(viewer["dropped"], 1, "marker {marker}");
        assert_eq!(viewer["output_found"], expected, "marker {marker}");
        assert_eq!(output.status.code(), Some(i32::from(!expected)));
        assert_eq!(viewer["bytes"], (1 << 20) + 2);
        let captured = viewer["output"].as_str().unwrap();
        assert_eq!(captured.as_bytes().last_chunk::<3>(), Some(b"ABC"));
    }
}

#[test]
fn cartridge_boot_matches_is_viewer_markers_only_across_clean_drains() {
    check_is_viewer_marker_continuity("boot", ["--instruction-budget", "6500000"]);
}

#[test]
fn cartridge_run_matches_is_viewer_markers_only_across_clean_drains() {
    check_is_viewer_marker_continuity("run", ["--fields", "8"]);
}

#[test]
fn cartridge_boot_writes_the_guest_sd_card_sectors_to_a_new_image() {
    const REGISTERS: u32 = 8; // t0
    const BUFFER: u32 = 13; // t5
    let mut payload = vec![
        0x0000_000du32, // BREAK if execution starts at the segment base
        0x3c08_bfff,    // lui t0, $bfff: SummerCart64 registers
        0x3c0d_bffe,    // lui t5, $bffe: SummerCart64 data buffer
        0x3c0b_a460,    // lui t3, $a460 (PI)
    ];
    // Unlock, initialize the card, put a marker in the buffer, then write
    // it to sector 2.
    for (value, offset, base) in [
        (0x5f55_4e4c, 0x10, REGISTERS),
        (0x4f43_4b5f, 0x10, REGISTERS),
        (1, 0x08, REGISTERS),
        (u32::from(b'i'), 0x00, REGISTERS),
        (u32::from_be_bytes(*b"SC64"), 0x00, BUFFER),
        (2, 0x04, REGISTERS),
        (u32::from(b'I'), 0x00, REGISTERS),
        (0x1ffe_0000, 0x04, REGISTERS),
        (1, 0x08, REGISTERS),
        (u32::from(b'S'), 0x00, REGISTERS),
    ] {
        pi_store(&mut payload, value, offset, base);
    }
    payload.extend([0x1000_ffff, 0]); // b .
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("cartridge-sd-card");
    std::fs::create_dir_all(&dir).unwrap();
    let image = dir.join("sd.z64");
    std::fs::write(&image, production_ipl3_rom(&payload)).unwrap();
    let card = dir.join("card.img");
    std::fs::write(&card, vec![0xa5; 4 * 512]).unwrap();
    let out = dir.join("card-out.img");
    let _ = std::fs::remove_file(&out);
    let boot = |extra: &[&std::ffi::OsStr]| {
        Command::new(env!("CARGO_BIN_EXE_pinch64"))
            .args(["cartridge", "boot"])
            .arg(&image)
            .args(["--instruction-budget", "2500000", "--format", "json"])
            .args(extra)
            .output()
            .unwrap()
    };
    let written = boot(&[
        "--sd-card".as_ref(),
        card.as_os_str(),
        "--sd-card-out".as_ref(),
        out.as_os_str(),
    ]);
    assert!(written.status.success(), "{written:?}");
    let boot_report: serde_json::Value = serde_json::from_slice(&written.stdout).unwrap();
    let mut expected = vec![0xa5; 4 * 512];
    expected[1024..1536].fill(0);
    expected[1024..1028].copy_from_slice(b"SC64");
    assert_eq!(std::fs::read(&out).unwrap(), expected);
    assert_eq!(std::fs::read(&card).unwrap(), vec![0xa5; 4 * 512]);

    // The output must be a new file.
    let again = boot(&[
        "--sd-card".as_ref(),
        card.as_os_str(),
        "--sd-card-out".as_ref(),
        out.as_os_str(),
    ]);
    assert_eq!(again.status.code(), Some(1));
    let replace_input = boot(&[
        "--sd-card".as_ref(),
        card.as_os_str(),
        "--sd-card-out".as_ref(),
        card.as_os_str(),
    ]);
    assert_eq!(replace_input.status.code(), Some(1));
    assert_eq!(std::fs::read(&card).unwrap(), vec![0xa5; 4 * 512]);

    // A field run attaches the same board.
    let run_out = dir.join("card-run-out.img");
    let _ = std::fs::remove_file(&run_out);
    let run = |extra: &[&std::ffi::OsStr]| {
        Command::new(env!("CARGO_BIN_EXE_pinch64"))
            .args(["cartridge", "run"])
            .arg(&image)
            .args(["--fields", "2", "--format", "json"])
            .args(extra)
            .output()
            .unwrap()
    };
    let written = run(&[
        "--sd-card".as_ref(),
        card.as_os_str(),
        "--sd-card-out".as_ref(),
        run_out.as_os_str(),
    ]);
    assert!(written.status.success(), "{written:?}");
    let report: serde_json::Value = serde_json::from_slice(&written.stdout).unwrap();
    assert_eq!(std::fs::read(&run_out).unwrap(), expected);
    // The immutable SD image stays attached. The changed sector must
    // survive the codec and remain exportable after the next request.
    let restored_out = dir.join("card-restored-out.img");
    let _ = std::fs::remove_file(&restored_out);
    let restored = run(&[
        "--sd-card".as_ref(),
        card.as_os_str(),
        "--sd-card-out".as_ref(),
        restored_out.as_os_str(),
        "--roundtrip-after".as_ref(),
        "1".as_ref(),
    ]);
    assert!(restored.status.success(), "{restored:?}");
    let mut resumed: serde_json::Value = serde_json::from_slice(&restored.stdout).unwrap();
    let checkpoint = resumed
        .as_object_mut()
        .unwrap()
        .remove("roundtrip")
        .unwrap();
    assert_eq!(checkpoint["status"], "restored");
    assert_eq!(resumed, report);
    assert_eq!(std::fs::read(&restored_out).unwrap(), expected);
    let again = run(&[
        "--sd-card".as_ref(),
        card.as_os_str(),
        "--sd-card-out".as_ref(),
        run_out.as_os_str(),
    ]);
    assert_eq!(again.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&again.stderr).contains("already exists"),
        "{again:?}"
    );
    assert_eq!(std::fs::read(&run_out).unwrap(), expected);
    assert_eq!(std::fs::read(&card).unwrap(), vec![0xa5; 4 * 512]);

    // A missing parent passes the destination check, then the export fails
    // after the guest writes. Both commands still report the resulting card.
    let missing_parent = dir.join("missing-sd-export-parent");
    assert!(!missing_parent.exists());
    let missing_out = missing_parent.join("card.img");
    let export = [
        "--sd-card".as_ref(),
        card.as_os_str(),
        "--sd-card-out".as_ref(),
        missing_out.as_os_str(),
    ];
    let mount = &export[..2];
    let expected_sha256: String = Sha256::digest(&expected)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let expected_sd_report = serde_json::json!({
        "written_sectors": 1,
        "sha256": expected_sha256,
        "written": true,
        "usb": {"packets": 0, "other_packets": 0, "dropped": 0, "text": ""},
    });
    for (command, mut successful, failed, unrequested) in [
        ("boot", boot_report, boot(&export), boot(mount)),
        ("run", report.clone(), run(&export), run(mount)),
    ] {
        assert_eq!(failed.status.code(), Some(1), "{command}: {failed:?}");
        let stderr = String::from_utf8_lossy(&failed.stderr);
        assert!(
            stderr.contains(&format!("SD card output {}", missing_out.display())),
            "{command}: {stderr}"
        );
        let failed_report: serde_json::Value = serde_json::from_slice(&failed.stdout)
            .unwrap_or_else(|error| panic!("{command}: {error}\n{stderr}"));
        assert_eq!(successful["sd_card"], expected_sd_report, "{command}");
        successful["sd_card"]["written"] = false.into();
        assert_eq!(failed_report, successful, "{command}");
        assert!(!String::from_utf8_lossy(&failed.stdout).contains("missing-sd-export-parent"));

        assert!(unrequested.status.success(), "{command}: {unrequested:?}");
        let unrequested_report: serde_json::Value =
            serde_json::from_slice(&unrequested.stdout).unwrap();
        successful["sd_card"]
            .as_object_mut()
            .unwrap()
            .remove("written");
        assert_eq!(unrequested_report, successful, "{command}");
    }
    assert!(!missing_parent.exists());
    assert_eq!(std::fs::read(&card).unwrap(), vec![0xa5; 4 * 512]);

    // A script that declares a start describes a console without the board.
    let script = dir.join("start.script");
    let sha = report["cartridge_sha256"].as_str().unwrap();
    std::fs::write(
        &script,
        format!("program {sha}\nstart boot\n0 0x0000 0 0\nend 2\n"),
    )
    .unwrap();
    let declared = run(&[
        "--sd-card".as_ref(),
        card.as_os_str(),
        "--input".as_ref(),
        script.as_os_str(),
    ]);
    assert_eq!(declared.status.code(), Some(1), "{declared:?}");
    assert!(
        String::from_utf8_lossy(&declared.stderr).contains("omit --sd-card"),
        "{declared:?}"
    );
}

#[test]
fn cartridge_boot_with_zero_budget_still_reports_a_stop_at_the_entry() {
    let fixture = include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("cartridge-boot-zero");
    std::fs::create_dir_all(&dir).unwrap();
    let image = dir.join("valid.z64");
    std::fs::write(&image, fixture).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_pinch64"))
        .args(["cartridge", "boot"])
        .arg(&image)
        .args(["--instruction-budget", "0", "--format", "json"])
        .args(["--stop-at", "0xFFFFFFFFA4000040"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["stop_reason"], "reached_pc");
    assert_eq!(report["retired"], 0);
}

#[test]
fn cartridge_run_services_a_session_with_launch_hardware() {
    let payload = [
        0x0000_000du32, // BREAK if execution starts at the segment base
        0x3c08_a070,    // lui t0, $a070 (uncached 7 MiB)
        0x3c09_6869,    // lui t1, "hi"
        0xad09_0000,    // sw t1, 0(t0)
        0x8d09_0000,    // lw t1, 0(t0): zero where no device answers
        0x1120_000a,    // beqz t1, the final loop
        0,
        0x3c08_b3ff, // lui t0, $b3ff
        0xad09_0020, // sw t1, $20(t0)
        0x3c0b_a460, // lui t3, $a460 (PI)
        0x8d6a_0010, // lw t2, $10(t3): PI_STATUS
        0x314a_0003, // andi t2, t2, 3
        0x1540_fffd, // bnez t2, the PI_STATUS load
        0,
        0x240c_0002, // addiu t4, zero, 2
        0xad0c_0014, // sw t4, $14(t0): send two bytes
        0x1000_ffff, // b .
        0,
    ];
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("cartridge-run");
    std::fs::create_dir_all(&dir).unwrap();
    let image = dir.join("hi.z64");
    std::fs::write(&image, production_ipl3_rom(&payload)).unwrap();
    let run = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_pinch64"))
            .args(["cartridge", "run"])
            .arg(&image)
            .args(["--fields", "8", "--format", "json"])
            .args(extra)
            .output()
            .unwrap()
    };

    let found = run(&["--expansion-pak", "--is-viewer", "--until-output", "hi"]);
    assert!(found.status.success(), "{found:?}");
    let report: serde_json::Value = serde_json::from_slice(&found.stdout).unwrap();
    assert_eq!(report["is_viewer"]["output"], "hi");
    assert_eq!(report["halt"], serde_json::Value::Null);
    assert_eq!(report["expansion_pak"], true);
    assert!(report["fields"].as_array().unwrap().len() < 8);

    // On the base console the 7 MiB store is dropped and its readback is
    // zero, so the guest skips the text and every request runs without it.
    let base = run(&["--is-viewer", "--until-output", "hi"]);
    assert_eq!(base.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_slice(&base.stdout).unwrap();
    assert_eq!(report["halt"], serde_json::Value::Null);
    assert_eq!(report["fields"].as_array().unwrap().len(), 8);
    assert_eq!(report["is_viewer"]["output"], "");
    assert_eq!(report["is_viewer"]["output_found"], false);
    assert!(String::from_utf8_lossy(&base.stderr).contains("did not appear"));

    if !cfg!(feature = "rdp") {
        let output = run(&["--expansion-pak", "--render"]);
        assert_eq!(output.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&output.stderr).contains("--features rdp"));
    }
}

#[test]
fn disk_drive_boots_refuse_an_ipl_no_drive_cic_authenticates() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("disk-drive-ipl");
    std::fs::create_dir_all(&dir).unwrap();
    let mut ipl = vec![0; 4 << 20];
    ipl[..4].copy_from_slice(&[0x80, 0x27, 0x07, 0x40]);
    let unsigned = dir.join("unsigned.n64");
    std::fs::write(&unsigned, &ipl).unwrap();
    let short = dir.join("short.n64");
    std::fs::write(&short, &ipl[..1 << 20]).unwrap();
    for action in [
        &["cartridge", "boot", "--instruction-budget", "1"][..],
        &["cartridge", "run", "--fields", "1"],
    ] {
        for (path, reason) in [
            (&unsigned, "matches no accepted CIC"),
            (&short, "is 4 MiB, not 1048576 bytes"),
        ] {
            let output = Command::new(env!("CARGO_BIN_EXE_pinch64"))
                .args(action)
                .arg("--disk-drive")
                .arg(path)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(1), "{action:?} {output:?}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains(reason), "{action:?}: {stderr}");
        }
    }
}

#[test]
fn a_disk_needs_the_drive_and_a_disk_image() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("disk-drive-disk");
    std::fs::create_dir_all(&dir).unwrap();
    let mut ipl = vec![0; 4 << 20];
    ipl[..4].copy_from_slice(&[0x80, 0x27, 0x07, 0x40]);
    let ipl_path = dir.join("ipl.n64");
    std::fs::write(&ipl_path, &ipl).unwrap();
    let disk = dir.join("short.ndd");
    std::fs::write(&disk, [0; 64]).unwrap();
    for action in [
        &["cartridge", "boot", "--instruction-budget", "1"][..],
        &["cartridge", "run", "--fields", "1"],
    ] {
        let without_drive = Command::new(env!("CARGO_BIN_EXE_pinch64"))
            .args(action)
            .arg("--disk")
            .arg(&disk)
            .arg(&ipl_path)
            .output()
            .unwrap();
        assert_eq!(
            without_drive.status.code(),
            Some(2),
            "{action:?} {without_drive:?}"
        );
        assert!(String::from_utf8_lossy(&without_drive.stderr).contains("--disk-drive"));

        let output = Command::new(env!("CARGO_BIN_EXE_pinch64"))
            .args(action)
            .args(["--disk-drive", "--disk"])
            .arg(&disk)
            .arg(&ipl_path)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{action:?} {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("64 bytes is not a 64DD NDD (64931840 bytes), MAME"),
            "{action:?}: {stderr}"
        );
    }
}

#[test]
fn a_cartridge_run_attaches_a_disk_drive_beside_the_cartridge() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("disk-drive-beside");
    std::fs::create_dir_all(&dir).unwrap();
    let cartridge = dir.join("cartridge.z64");
    std::fs::write(
        &cartridge,
        include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64"),
    )
    .unwrap();
    // No drive CIC authenticates this IPL; beside a cartridge none needs to.
    let mut ipl = vec![0; 4 << 20];
    ipl[..4].copy_from_slice(&[0x80, 0x27, 0x07, 0x40]);
    let ipl_path = dir.join("ipl.n64");
    std::fs::write(&ipl_path, &ipl).unwrap();
    let short_ipl = dir.join("short.n64");
    std::fs::write(&short_ipl, &ipl[..1 << 20]).unwrap();
    let disk = dir.join("short.ndd");
    std::fs::write(&disk, [0; 64]).unwrap();
    let run = |args: &[&std::ffi::OsStr]| {
        Command::new(env!("CARGO_BIN_EXE_pinch64"))
            .args(["cartridge", "run", "--fields", "1"])
            .args(args)
            .arg(&cartridge)
            .output()
            .unwrap()
    };

    // The fixture stops at the same word with or without the drive, under
    // the cartridge's identity; only the state digest, which covers the
    // drive, differs, and the report names the drive's IPL last.
    let lines = |output: &std::process::Output| {
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter(|line| !line.starts_with("State digest"))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let alone = run(&[]);
    let beside = run(&["--disk-drive-ipl".as_ref(), ipl_path.as_os_str()]);
    assert_eq!(beside.status.code(), alone.status.code(), "{beside:?}");
    assert!(lines(&alone)[0].starts_with("Cartridge SHA-256"));
    let mut beside_lines = lines(&beside);
    assert_eq!(
        beside_lines.pop().unwrap(),
        format!(
            "Disk drive IPL SHA-256 {}",
            Sha256::digest(&ipl)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        )
    );
    assert_eq!(beside_lines, lines(&alone));
    let digest = |output: &std::process::Output| {
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .find(|line| line.starts_with("State digest"))
            .map(str::to_owned)
    };
    assert!(digest(&alone).is_some());
    assert_ne!(digest(&beside), digest(&alone), "the drive is in the state");

    // A script that declares a start describes a console without the drive.
    let sha = lines(&alone)[0]
        .strip_prefix("Cartridge SHA-256 ")
        .unwrap()
        .to_owned();
    let script = dir.join("start.script");
    std::fs::write(
        &script,
        format!("program {sha}\nstart boot\n0 0x0000 0 0\nend 1\n"),
    )
    .unwrap();
    let declared = run(&[
        "--disk-drive-ipl".as_ref(),
        ipl_path.as_os_str(),
        "--input".as_ref(),
        script.as_os_str(),
    ]);
    assert_eq!(declared.status.code(), Some(1), "{declared:?}");
    assert!(
        String::from_utf8_lossy(&declared.stderr).contains("omit --disk-drive-ipl"),
        "{declared:?}"
    );

    // Outputs never overwrite the drive's IPL or disk.
    let full_disk = dir.join("full.ndd");
    std::fs::write(&full_disk, [0; 64]).unwrap();
    for (output, target) in [("--save-out", &ipl_path), ("--save-out", &full_disk)] {
        let aliased = run(&[
            "--disk-drive-ipl".as_ref(),
            ipl_path.as_os_str(),
            "--disk".as_ref(),
            full_disk.as_os_str(),
            output.as_ref(),
            target.as_os_str(),
        ]);
        assert_eq!(aliased.status.code(), Some(1), "{aliased:?}");
        assert!(
            String::from_utf8_lossy(&aliased.stderr).contains("needs its own file"),
            "{aliased:?}"
        );
    }
    assert_eq!(std::fs::read(&ipl_path).unwrap(), ipl);
    assert_eq!(std::fs::read(&full_disk).unwrap(), [0; 64]);

    let both = run(&[
        "--disk-drive".as_ref(),
        "--disk-drive-ipl".as_ref(),
        ipl_path.as_os_str(),
    ]);
    assert_eq!(both.status.code(), Some(2), "{both:?}");

    for (args, reason) in [
        (
            ["--disk-drive-ipl".as_ref(), short_ipl.as_os_str()],
            "is 4 MiB, not 1048576 bytes",
        ),
        (
            ["--disk".as_ref(), disk.as_os_str()],
            "64 bytes is not a 64DD NDD (64931840 bytes), MAME",
        ),
    ] {
        let mut args = args.to_vec();
        if args[0] == "--disk" {
            args.extend(["--disk-drive-ipl".as_ref(), ipl_path.as_os_str()]);
        }
        let output = run(&args);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(reason), "{stderr}");
    }
}

#[test]
fn a_disk_run_writes_the_disk_with_the_guests_writes_to_a_new_file() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("disk-out");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let cartridge = dir.join("cartridge.z64");
    std::fs::write(
        &cartridge,
        include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64"),
    )
    .unwrap();
    let mut ipl = vec![0; 4 << 20];
    ipl[..4].copy_from_slice(&[0x80, 0x27, 0x07, 0x40]);
    let ipl_path = dir.join("ipl.n64");
    std::fs::write(&ipl_path, &ipl).unwrap();
    // A retail disk of type 0 with only its system blocks.
    const BLOCK: usize = 232 * 85;
    let mut record = [0u8; 0xe8];
    record[..4].copy_from_slice(&0xe848_d316u32.to_be_bytes());
    record[4] = 0x10;
    record[5] = 0x10;
    record[0x18..0x1c].fill(0xff);
    record[0x1c] = 0x80;
    let mut disk = vec![0; 0x3dec800];
    for lba in [0, 1, 8, 9] {
        for sector in disk[lba * BLOCK..(lba + 1) * BLOCK]
            .as_chunks_mut::<0xe8>()
            .0
        {
            *sector = record;
        }
    }
    let disk_path = dir.join("disk.ndd");
    std::fs::write(&disk_path, &disk).unwrap();
    let out = dir.join("out.ndd");
    let run = |args: &[&std::ffi::OsStr]| {
        Command::new(env!("CARGO_BIN_EXE_pinch64"))
            .args(["cartridge", "run", "--fields", "1", "--format", "json"])
            .arg("--disk-drive-ipl")
            .arg(&ipl_path)
            .arg("--disk")
            .arg(&disk_path)
            .args(args)
            .arg(&cartridge)
            .output()
            .unwrap()
    };

    // The fixture never touches the drive: the new file is the disk as given.
    let output = run(&["--disk-out".as_ref(), out.as_os_str()]);
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["disk"]["written_blocks"], 0, "{output:?}");
    assert_eq!(report["disk"]["written"], true);
    assert_eq!(
        report["disk"]["sha256"].as_str().unwrap(),
        Sha256::digest(&disk)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    assert_eq!(std::fs::read(&out).unwrap(), disk);

    // The file must be new, and must not be the disk being read.
    for target in [&out, &disk_path] {
        let refused = run(&["--disk-out".as_ref(), target.as_os_str()]);
        assert_eq!(refused.status.code(), Some(1), "{refused:?}");
    }
    assert_eq!(std::fs::read(&disk_path).unwrap(), disk);

    // Without a disk there is nothing to write.
    let without = Command::new(env!("CARGO_BIN_EXE_pinch64"))
        .args(["cartridge", "run", "--fields", "1", "--disk-out"])
        .arg(dir.join("other.ndd"))
        .arg(&cartridge)
        .output()
        .unwrap();
    assert_eq!(without.status.code(), Some(2), "{without:?}");
}

/// A retail 64DD block of zone 0.
const BLOCK: usize = 232 * 85;

/// A cartridge, an authored 64DD IPL and two retail disks of type 0 with
/// only their system blocks, differing in their last byte, in a fresh
/// directory named `name`.
struct DiskFixture {
    dir: std::path::PathBuf,
    cartridge: std::path::PathBuf,
    ipl: Vec<u8>,
    ipl_path: std::path::PathBuf,
    first: Vec<u8>,
    first_path: std::path::PathBuf,
    second: Vec<u8>,
    second_path: std::path::PathBuf,
    first_sha: String,
    second_sha: String,
    hex: fn(&[u8]) -> String,
}

fn disk_fixture(name: &str) -> DiskFixture {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let cartridge = dir.join("cartridge.z64");
    std::fs::write(
        &cartridge,
        include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64"),
    )
    .unwrap();
    let mut ipl = vec![0; 4 << 20];
    ipl[..4].copy_from_slice(&[0x80, 0x27, 0x07, 0x40]);
    let ipl_path = dir.join("ipl.n64");
    std::fs::write(&ipl_path, &ipl).unwrap();
    // Two retail disks of type 0 with only their system blocks, differing
    // in their last byte.
    let mut record = [0u8; 0xe8];
    record[..4].copy_from_slice(&0xe848_d316u32.to_be_bytes());
    record[4] = 0x10;
    record[5] = 0x10;
    record[0x18..0x1c].fill(0xff);
    record[0x1c] = 0x80;
    let mut first = vec![0; 0x3dec800];
    for lba in [0, 1, 8, 9] {
        for sector in first[lba * BLOCK..(lba + 1) * BLOCK]
            .as_chunks_mut::<0xe8>()
            .0
        {
            *sector = record;
        }
    }
    let mut second = first.clone();
    *second.last_mut().unwrap() = 1;
    let hex = |bytes: &[u8]| {
        Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    let (first_sha, second_sha) = (hex(&first), hex(&second));
    let first_path = dir.join("first.ndd");
    let second_path = dir.join("second.ndd");
    std::fs::write(&first_path, &first).unwrap();
    std::fs::write(&second_path, &second).unwrap();
    DiskFixture {
        dir,
        cartridge,
        ipl,
        ipl_path,
        first,
        first_path,
        second,
        second_path,
        first_sha,
        second_sha,
        hex,
    }
}

#[test]
fn disk_changes_swap_disks_between_requests() {
    let DiskFixture {
        dir,
        cartridge,
        ipl,
        ipl_path,
        first,
        first_path,
        second,
        second_path,
        first_sha,
        second_sha,
        hex,
    } = disk_fixture("disk-change");
    let run = |args: &[&std::ffi::OsStr]| {
        let output = Command::new(env!("CARGO_BIN_EXE_pinch64"))
            .args(["cartridge", "run", "--fields", "1", "--format", "json"])
            .arg("--disk-drive-ipl")
            .arg(&ipl_path)
            .args(args)
            .arg(&cartridge)
            .output()
            .unwrap();
        let report: serde_json::Value =
            serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}"));
        (output, report)
    };
    let change = |text: &str| -> std::ffi::OsString { format!("--disk-change={text}").into() };
    let at = |path: &std::path::Path| change(&format!("0:{}", path.display()));

    // Swap to the second disk and back; the first goes back in as the guest
    // left it, and is in the drive at the end.
    let out = dir.join("out.ndd");
    let (_, report) = run(&[
        "--disk".as_ref(),
        first_path.as_os_str(),
        &change("0:none"),
        &at(&second_path),
        &change("0:none"),
        &at(&first_path),
        "--disk-out".as_ref(),
        out.as_os_str(),
    ]);
    let changes = report["disk_changes"].as_array().unwrap();
    let summary: Vec<_> = changes
        .iter()
        .map(|change| {
            (
                change["request"].as_u64().unwrap(),
                change["change"].as_str().unwrap(),
                change["sha256"].as_str().unwrap(),
                change["outcome"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (0, "eject", first_sha.as_str(), "done"),
            (0, "insert", second_sha.as_str(), "done"),
            (0, "eject", second_sha.as_str(), "done"),
            (0, "insert", first_sha.as_str(), "done"),
        ]
    );
    assert_eq!(changes[0]["written_blocks"], 0);
    assert!(changes[1].get("written_blocks").is_none());
    assert_eq!(report["disk"]["sha256"], first_sha.as_str());
    assert_eq!(report["disk"]["written"], true);
    assert_eq!(std::fs::read(&out).unwrap(), first);

    // A disk inserted into an empty drive at the start. Reports name the
    // drive's IPL.
    let (_, report) = run(&[&at(&second_path)]);
    assert_eq!(report["disk_changes"][0]["outcome"], "done");
    assert_eq!(report["disk"]["sha256"], second_sha.as_str());
    assert_eq!(report["disk_drive"]["ipl_sha256"], hex(&ipl).as_str());

    // A D64 image goes in as its NDD form, which --disk-out writes: a
    // development disk with ROM LBAs 24–25 and no RAM area.
    let mut d64 = vec![0; 0x200];
    d64[0x1c] = 0x80;
    d64[0xe0..0xe2].copy_from_slice(&1u16.to_be_bytes());
    d64[0xe2..0xe6].fill(0xff);
    d64.extend(vec![0x5a; 2 * BLOCK]);
    let d64_path = dir.join("disk.d64");
    std::fs::write(&d64_path, &d64).unwrap();
    let d64_out = dir.join("d64.ndd");
    let (_, report) = run(&[
        "--disk".as_ref(),
        d64_path.as_os_str(),
        "--disk-out".as_ref(),
        d64_out.as_os_str(),
    ]);
    let ndd = std::fs::read(&d64_out).unwrap();
    assert_eq!(ndd.len(), 0x3dec800);
    assert_eq!(ndd[24 * BLOCK..26 * BLOCK], d64[0x200..]);
    assert_eq!(report["disk"]["sha256"], hex(&ndd).as_str());

    // A full drive refuses another disk, an empty one has nothing to eject,
    // and an empty drive at the end writes nothing; each fails the run.
    // The fixture halts in its first request, so every run here exits 1;
    // the reported problems show what failed.
    let problems =
        |output: &std::process::Output| String::from_utf8_lossy(&output.stderr).into_owned();
    for (changes, outcome) in [
        (vec![at(&second_path)], "insert occupied"),
        (vec![change("0:none"), change("0:none")], "eject empty"),
    ] {
        let mut args = vec!["--disk".as_ref(), first_path.as_os_str()];
        args.extend(changes.iter().map(|change| change.as_os_str()));
        let (output, report) = run(&args);
        assert!(
            problems(&output).contains(&format!("--disk-change before request 0: {outcome}")),
            "{output:?}"
        );
        let changes = report["disk_changes"].as_array().unwrap();
        assert_eq!(
            changes.last().unwrap()["outcome"],
            outcome.split_once(' ').unwrap().1
        );
    }
    let empty = dir.join("empty.ndd");
    let (output, report) = run(&[
        "--disk".as_ref(),
        first_path.as_os_str(),
        &change("0:none"),
        "--disk-out".as_ref(),
        empty.as_os_str(),
    ]);
    assert!(
        problems(&output).contains("held no disk at the end"),
        "{output:?}"
    );
    assert_eq!(report["disk"]["inserted"], false);
    assert_eq!(report["disk"]["written"], false);
    assert!(!empty.exists());
    // So does a drive that never held one.
    let (output, report) = run(&["--disk-out".as_ref(), empty.as_os_str()]);
    assert!(
        problems(&output).contains("held no disk at the end"),
        "{output:?}"
    );
    assert_eq!(report["disk"]["inserted"], false);
    assert_eq!(report["disk"]["written"], false);
    assert!(!empty.exists());

    // A change must come before the last request, and a disk file is
    // never overwritten.
    let late = Command::new(env!("CARGO_BIN_EXE_pinch64"))
        .args(["cartridge", "run", "--fields", "1", "--disk-drive-ipl"])
        .arg(&ipl_path)
        .arg(change("1:none"))
        .arg(&cartridge)
        .output()
        .unwrap();
    assert_eq!(late.status.code(), Some(1), "{late:?}");
    assert!(
        problems(&late)
            .contains("--disk-change request numbers must be less than the request count"),
        "{late:?}"
    );
    let output = Command::new(env!("CARGO_BIN_EXE_pinch64"))
        .args(["cartridge", "run", "--fields", "1", "--disk-drive-ipl"])
        .arg(&ipl_path)
        .arg(at(&second_path))
        .arg("--disk-out")
        .arg(&second_path)
        .arg(&cartridge)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(std::fs::read(&second_path).unwrap(), second);
}

#[test]
fn a_movie_records_the_disk_drive_and_its_disk_changes() {
    let DiskFixture {
        dir,
        cartridge,
        ipl,
        ipl_path,
        first_path,
        second_path,
        first_sha,
        second_sha,
        hex,
        ..
    } = disk_fixture("disk-movie");
    let run = |args: &[&std::ffi::OsStr]| {
        Command::new(env!("CARGO_BIN_EXE_pinch64"))
            .args(["cartridge", "run"])
            .args(args)
            .arg(&cartridge)
            .output()
            .unwrap()
    };
    let drive = |disk: &std::path::Path| -> Vec<std::ffi::OsString> {
        vec![
            "--disk-drive-ipl".into(),
            ipl_path.clone().into(),
            "--disk".into(),
            disk.into(),
        ]
    };
    // All three changes precede the first request, in order. With the
    // measured nominal PI read service the authored boot uses one no-field
    // request before the same unsupported instruction halts the next one.
    let changes = [
        "--disk-change=0:none".to_owned(),
        format!("--disk-change=0:{}", second_path.display()),
        "--disk-change=0:none".to_owned(),
    ];
    let movie = dir.join("drive.movie");
    let mut record: Vec<std::ffi::OsString> = vec!["--fields".into(), "2".into()];
    record.extend(drive(&first_path));
    record.extend(changes.iter().map(Into::into));
    record.extend(["--movie-out".into(), movie.clone().into()]);
    fn args(list: &[std::ffi::OsString]) -> Vec<&std::ffi::OsStr> {
        list.iter().map(std::ffi::OsString::as_os_str).collect()
    }
    // Recording the declared halt exits 1. Replaying that exact halt is
    // a successful verification. Keep both request rows and the halt.
    let recorded = run(&args(&record));
    let stdout = String::from_utf8_lossy(&recorded.stdout);
    assert!(
        recorded.status.code() == Some(1)
            && stdout.contains("Movie written 2 requests")
            && stdout.contains("Field 1 no_field ticks ")
            && stdout.contains("Field 2 halted ticks ")
            && stdout.contains("Halt unsupported_instruction: word 0x50005000")
            && stdout.contains("Halt PC 0xFFFFFFFF80004404 ticks ")
            && recorded.stderr.is_empty(),
        "{recorded:?}"
    );
    let text = std::fs::read_to_string(&movie).unwrap();
    // The drive and the changes come after the script, in their order.
    let tail: Vec<&str> = text
        .lines()
        .skip_while(|line| !line.starts_with("end "))
        .skip(1)
        .take_while(|line| *line != "trace")
        .collect();
    assert_eq!(
        tail,
        [
            format!("disk-drive {} disk {first_sha}", hex(&ipl)),
            "disk 0 none".to_owned(),
            format!("disk 0 {second_sha}"),
            "disk 0 none".to_owned(),
            "halt unsupported_instruction".to_owned(),
        ]
    );

    // The same drive, disks and changes replay the run row for row.
    let mut replay: Vec<std::ffi::OsString> = drive(&first_path);
    replay.extend(changes.iter().map(Into::into));
    replay.extend(["--movie".into(), movie.clone().into()]);
    let replayed = run(&args(&replay));
    let stdout = String::from_utf8_lossy(&replayed.stdout);
    assert!(
        replayed.status.success()
            && stdout.contains("Movie halt unsupported_instruction during request 1")
            && stdout.contains("Verify complete 2 of 2 requests matched")
            && stdout.contains("Halt unsupported_instruction: word 0x50005000")
            && stdout.contains("Halt PC 0xFFFFFFFF80004404 ticks ")
            && replayed.stderr.is_empty(),
        "{replayed:?}"
    );

    // A replay without the changes, with another disk at boot or without
    // the drive is refused before boot, naming what differs.
    let refused = |list: Vec<std::ffi::OsString>, expected: &str| {
        let mut list = list;
        list.extend(["--movie".into(), movie.clone().into()]);
        let output = run(&args(&list));
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(expected), "{stderr}");
    };
    refused(
        drive(&first_path),
        "the movie's disk changes are disk 0 none",
    );
    let mut other = drive(&second_path);
    other.extend(changes.iter().map(Into::into));
    refused(other, "the movie was recorded with `disk-drive");
    refused(Vec::new(), "but this run has no 64DD");

    // A movie recorded without the drive does not replay with one.
    let plain = dir.join("plain.movie");
    let output = run(&args(&[
        "--fields".into(),
        "1".into(),
        "--movie-out".into(),
        plain.clone().into(),
    ]));
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("Movie written"),
        "{output:?}"
    );
    let mut with_drive = drive(&first_path);
    with_drive.extend(["--movie".into(), plain.into()]);
    let output = run(&args(&with_drive));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("recorded with no 64DD"), "{stderr}");
}
