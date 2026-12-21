// SPDX-License-Identifier: GPL-3.0-or-later

//! The pinned libdragon USB log (`tests/fixtures/libdragon-sc64-usb`):
//! libdragon's UNFLoader driver finds the SummerCart64 board, sends a
//! heartbeat, then sends each `debugf` line as a text packet from SDRAM it
//! wrote by PI DMA. The independent expectation is the program's own text.

use super::*;

const FIXTURE: &str = "tests/fixtures/libdragon-sc64-usb";
const TEXT: &str = "P64-USB start\nP64-USB line 0\nP64-USB line 1\nP64-USB line 2\nP64-USB done\n";

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(FIXTURE)
        .join(name)
}

fn card() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("homebrew-usb");
    std::fs::create_dir_all(&dir).unwrap();
    let card = dir.join("card.img");
    std::fs::write(&card, [0; 512]).unwrap();
    card
}

fn usb_report() -> Value {
    serde_json::json!({
        "packets": 6,
        "other_packets": 1,
        "dropped": 0,
        "text": TEXT,
    })
}

#[test]
fn debug_text_reaches_the_usb_host_in_boot_and_field_runs() {
    let rom = fixture("usblog.z64");
    let card = card();
    let output = pinch64(&[
        "cartridge",
        "boot",
        "--instruction-budget",
        "4000000",
        "--format",
        "json",
        "--sd-card",
        card.to_str().unwrap(),
        rom.to_str().unwrap(),
    ]);
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(output.status.success(), "{report}");
    // The program idles after its last line instead of stopping.
    assert_eq!(report["stop_reason"], "budget_exhausted", "{report}");
    assert_eq!(report["sd_card"]["usb"], usb_report());

    let (output, run) = run_json(
        &rom,
        &["--fields", "10", "--sd-card", card.to_str().unwrap()],
    );
    assert!(output.status.success(), "{run}");
    assert_eq!(run["sd_card"]["usb"], usb_report());

    let text = pinch64(&[
        "cartridge",
        "boot",
        "--instruction-budget",
        "4000000",
        "--sd-card",
        card.to_str().unwrap(),
        rom.to_str().unwrap(),
    ]);
    assert!(text.status.success());
    let stdout = String::from_utf8(text.stdout).unwrap();
    assert!(
        stdout.contains(&format!(
            "SC64 USB packets 6\nSC64 USB other packets 1\nSC64 USB dropped 0\n\
             --- SC64 USB text ---\n{TEXT}--- end SC64 USB text ---\n"
        )),
        "{stdout}"
    );
}

#[test]
fn without_the_board_the_program_runs_and_reports_no_usb() {
    let (output, run) = run_json(&fixture("usblog.z64"), &["--fields", "10"]);
    assert!(output.status.success(), "{run}");
    assert_eq!(run["fields"].as_array().unwrap().len(), 10, "{run}");
    assert!(run.get("sd_card").is_none(), "{run}");
}
