// SPDX-License-Identifier: GPL-3.0-or-later

//! The pinned libdragon overlay (`tests/fixtures/libdragon-overlay`): the
//! program runs `slot`, copies `replacement` over it as an overlay loader
//! does, and runs `slot` again. The guest's own IS-Viewer output says what
//! each call returned, and the source gives the instruction words of both.
//! `cartridge run --symbols --code-record` must report the second fill of
//! `slot` as the first code that differs from the ELF, at the guest time
//! it ran.

use super::*;

const FIXTURE: &str = "tests/fixtures/libdragon-overlay";

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(FIXTURE)
        .join(name)
}

/// `jr $ra` with `li $v0, N` in its delay slot, padded with zero words to
/// a 32-byte line, as lowercase hex.
fn slot_line(returns: u8) -> String {
    format!("03e000082402000{returns}{}", "0".repeat(48))
}

#[test]
fn a_loaded_overlay_is_named_when_it_first_runs() {
    let rom = fixture("overlay.z64");
    let elf = fixture("overlay.elf");
    let scratch = Scratch::new("overlay-symbols");
    let plain_record = scratch.0.join("plain.jsonl");
    let record = scratch.0.join("record.jsonl");
    let base = ["--fields", "10", "--is-viewer", "--code-record"];
    let (_, plain) = run_json(
        &rom,
        &[&base[..], &[plain_record.to_str().unwrap()]].concat(),
    );
    let (output, run) = run_json(
        &rom,
        &[
            &base[..],
            &[record.to_str().unwrap(), "--symbols", elf.to_str().unwrap()],
        ]
        .concat(),
    );
    assert!(output.status.success(), "{run}");
    // Naming code changes nothing the guest sees.
    for key in ["fields", "state_digest", "is_viewer", "halt"] {
        assert_eq!(run[key], plain[key], "{key}");
    }
    assert_eq!(
        std::fs::read(&record).unwrap(),
        std::fs::read(&plain_record).unwrap()
    );

    // The guest ran slot before and after the copy.
    let text = run["is_viewer"]["output"].as_str().unwrap();
    assert!(
        text.contains("P64-OVERLAY slot 0x8000e9c0 returns 1\n"),
        "{text}"
    );
    assert!(
        text.contains("P64-OVERLAY loaded, slot returns 2\n"),
        "{text}"
    );

    // The record holds both versions of slot's line, in guest order.
    let fills: Vec<(u64, String)> = std::fs::read_to_string(&record)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|entry| entry["line"]["physical"] == "0x0000E9C0")
        .map(|entry| {
            (
                entry["line"]["ticks"].as_u64().unwrap(),
                entry["line"]["bytes"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(fills.len(), 2, "{fills:?}");
    assert_eq!(fills[0].1, slot_line(1));
    assert_eq!(fills[1].1, slot_line(2));
    assert!(fills[0].0 < fills[1].0);

    // Only the loaded version differs from the ELF, from its first fill.
    let checked = &run["symbols"]["fills"];
    assert_eq!(checked["differing"], 1, "{checked}");
    assert_eq!(
        checked["matching"].as_u64().unwrap()
            + checked["differing"].as_u64().unwrap()
            + checked["outside_elf"].as_u64().unwrap(),
        checked["lines"].as_u64().unwrap()
    );
    assert_eq!(
        checked["first_differs"],
        serde_json::json!({
            "ticks": fills[1].0,
            "word": {
                "address": "0xFFFFFFFF8000E9C4",
                "status": "memory_differs",
                "symbol": "slot",
                "offset": 4,
            },
        })
    );
    // The check at the stop sees the same function.
    assert_eq!(run["symbols"]["code"]["memory_differs"], 1);
    assert_eq!(run["symbols"]["code"]["first_differs"]["symbol"], "slot");

    // Without a record there are no fills to check.
    let (_, run) = run_json(&rom, &["--fields", "2", "--symbols", elf.to_str().unwrap()]);
    assert!(run["symbols"]["fills"].is_null(), "{run}");
}

/// `flips.bps` comes from Flips, not from this project's code, and uses
/// every BPS action. Its README gives the target's digest.
#[test]
fn a_patch_from_flips_boots_the_game_it_describes() {
    let patch = fixture("flips.bps");
    let (output, run) = run_json(
        &fixture("overlay.z64"),
        &[
            "--fields",
            "10",
            "--is-viewer",
            "--patch",
            patch.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{run}");
    assert_eq!(
        run["cartridge_sha256"],
        "7868ff025d736c0bcb321669238b3396ac19a75c68090d2bae7c56d1909c348b"
    );
    assert_eq!(
        run["patches"]["original_sha256"],
        "bdb794689cbcd3bd1b7767745ddd1195167eab708e82260595f18dde954d87a7"
    );
    let text = run["is_viewer"]["output"].as_str().unwrap();
    assert!(
        text.contains("P64-OVERLAY edited, slot returns 2\n"),
        "{text}"
    );
}
