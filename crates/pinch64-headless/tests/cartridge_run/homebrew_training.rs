// SPDX-License-Identifier: GPL-3.0-or-later

//! The pinned training scene (`tests/fixtures/libdragon-training`) through
//! `pinch64 cartridge run`, drawn and with `--discard-draws`. The scene never
//! reads a pixel back, so only the memory it draws into may differ.

use super::*;

fn rom() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/libdragon-training/training.z64")
}

fn scene(mode: &str) -> Value {
    let (output, run) = run_json(&rom(), &["--fields", "24", "--ai-activity", mode]);
    assert!(output.status.success(), "{run}");
    run
}

/// Needs a Vulkan device for the drawn run, as the other scenes do.
#[test]
fn discarded_draws_change_neither_timing_nor_sound() {
    let mut discarded = scene("--discard-draws");
    let mut drawn = scene("--render");
    assert_eq!(discarded["draws_discarded"], true);
    assert_eq!(discarded["renderer"], Value::Null);
    assert!(drawn.get("draws_discarded").is_none());

    let mut pictures = std::collections::BTreeSet::new();
    for field in drawn["fields"].as_array_mut().unwrap() {
        let scanout = field.as_object_mut().unwrap().remove("scanout");
        if let Some(digest) = scanout.unwrap()["rgb_sha256"].as_str() {
            pictures.insert(digest.to_owned());
        }
    }
    assert!(pictures.len() > 3, "the scene moves: {}", pictures.len());
    for field in discarded["fields"].as_array_mut().unwrap() {
        let scanout = field.as_object_mut().unwrap().remove("scanout");
        assert_eq!(scanout, Some(Value::Null));
    }
    assert_eq!(discarded["fields"], drawn["fields"]);
    assert_eq!(discarded["audio"], drawn["audio"]);
}

#[test]
fn a_text_report_says_that_draws_were_discarded() {
    let rom = rom();
    let base = ["cartridge", "run", "--fields", "1", "--discard-draws"];
    let output = pinch64(&[&base[..], &[rom.to_str().unwrap()]].concat());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("Renderer none, draws discarded\n"), "{text}");
}

#[test]
fn discarded_draws_exclude_rendering_states_and_movies() {
    let rom = rom();
    for arguments in [
        &["--render"][..],
        &["--movie-out", "new.movie"],
        &["--movie", "old.movie"],
        &["--state", "old.state"],
        &["--state-out", "0=new.state"],
        &["--roundtrip-after", "1"],
        // These need --render, which a conflicting option would lift.
        &["--render-scale", "2"],
        &["--no-vi-gamma-dither"],
        &["--rdp-draws"],
        &["--scanout", "new.ppm"],
        &["--shots", ".", "--shot-fields", "0"],
        &["--shot-fields", "0"],
        &["--picture-stats"],
        &["--route", "old.route"],
        &["--route-script-out", "new.script"],
        &["--snap-station", "--snap-station-out", "."],
    ] {
        let base = ["cartridge", "run", "--fields", "2", "--discard-draws"];
        let output = pinch64(&[&base[..], arguments, &[rom.to_str().unwrap()]].concat());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{arguments:?}: {stderr}");
        assert!(stderr.contains("cannot be used with"), "{stderr}");
    }
}
