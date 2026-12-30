// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

#[test]
fn rerun_requires_new_files_even_when_the_contents_would_match() -> Result<()> {
    let out = tempfile::tempdir()?;
    let path = out.path().join("input.script");
    let capture = || Capture::before(path.clone());
    assert!(capture()?.read().is_err());
    let first = capture()?;
    fs::write(&path, "start fresh")?;
    assert_eq!(first.read()?, "start fresh");
    assert!(capture()?.read().is_err());
    let again = capture()?;
    let next = out.path().join("staged");
    fs::write(&next, "start fresh")?;
    fs::rename(&next, &path)?;
    assert_eq!(again.read()?, "start fresh");
    Ok(())
}

// Independent XRGB8888 colours from the M1 region table. Every row has
// 160 pixels in each colour, with red at upper right and green/blue below.
fn picture(red: u8, green: u8, blue: u8) -> String {
    let mut data = Vec::with_capacity(320 * 240 * 4);
    for y in 0..240 {
        for x in 0..320 {
            data.extend_from_slice(&match (y < 120, x < 160) {
                (true, true) => [blue, green, red, 0],
                (true, false) => [0, 0, 255, 0],
                (false, true) => [0, 255, 0, 0],
                (false, false) => [255, 0, 0, 0],
            });
        }
    }
    format!("320x240:{}", hex::encode(Sha256::digest(data)))
}

#[test]
fn only_the_two_fields_after_release_can_still_supply_the_held_picture() -> Result<()> {
    let first = picture(140, 0, 0);
    let second = picture(66, 0, 132);
    assert_eq!(scanout_digest(0x8800), first);
    assert_eq!(scanout_digest(0x4021), second);
    let record = "program example\nstart fresh\n0 0x8800 32 -16\n3 0x4021 0 127 # next\nend 7\n";
    for (field, wanted) in [(4, true), (5, false)] {
        let mut phase = json!({"checks":{}});
        inspect_input(
            &mut phase,
            record,
            &format!("{field} state {first} audio\n6 state {second} audio\n"),
        )?;
        assert_eq!(
            phase["checks"]["guest draws every recorded button state"],
            wanted
        );
        assert_eq!(phase["guest scanouts"]["0x8800 from field 0"], wanted);
        assert_eq!(phase["guest scanouts"]["0x4021 from field 3"], true);
        assert_eq!(
            phase["recorded states"],
            json!([[34816, 32, -16], [16417, 0, 127]])
        );
        assert!(phase.get("hint").is_none());
    }
    Ok(())
}

#[test]
fn compare_signed_sticks_chords_and_unmapped_states_in_recording_order() -> Result<()> {
    // Controller 1 starts neutral. Consecutive repeats collapse, but
    // a neutral state between two buttons remains significant.
    let record = "1 0x0000 0 0
2 0x8000 0 0
3 0x4000 0 0
4 0x2000 0 0
5 0x0000 0 0
6 0x1000 0 0
7 0x0800 0 0
8 0x0400 0 0
9 0x0200 0 0
10 0x0100 0 0
11 0x0020 0 0
12 0x0010 0 0
13 0x0008 0 0
14 0x0004 0 0
15 0x0002 0 0
16 0x0001 0 0
17 0x0000 64 32
18 0x0000 -100 -50
19 0xF000 0 0
20 0x0000 0 0";
    let mut phase = json!({"checks":{}});
    inspect_input(&mut phase, record, "")?;
    assert_eq!(
        phase["checks"]["recorded controller states match the pad"],
        true
    );
    assert_eq!(
        phase["checks"]["guest draws every recorded button state"],
        false
    );
    let mut short = json!({"checks":{}});
    inspect_input(&mut short, "1 0x8000 0 0\n3 0 0 0\n", "")?;
    assert_eq!(
        short["checks"]["recorded controller states match the pad"],
        false
    );
    assert!(short["hint"].as_str().unwrap().contains("--hold"));
    assert!(recording("1 0 0 0\n1 0x8000 0 0").is_err());
    assert!(recording("0 0x8000 -200 0").is_err());
    Ok(())
}

#[test]
fn motor_upload_play_and_stillness_are_distinct_observations() {
    let mut phase = json!({"checks":{},"stderr":[]});
    let log = [
        (
            1.,
            json!({"kind":"upload","effect":1,"type":80,"accepted":true,"strong":65535,"weak":65535}),
        ),
        (
            2.,
            json!({"kind":"play","effect":1,"count":1,"strong":65535,"weak":65535}),
        ),
        (
            3.,
            json!({"kind":"upload","effect":1,"type":80,"accepted":true,"strong":0,"weak":0}),
        ),
        (4., json!({"kind":"erase","effect":1})),
    ];
    inspect_rumble(&mut phase, &log, true, true);
    assert!(
        phase["checks"]
            .as_object()
            .unwrap()
            .values()
            .all(|v| v == true)
    );
    phase["stderr"] = json!(["controller 1's gamepad cannot vibrate"]);
    inspect_rumble(&mut phase, &log[..1], false, true);
    assert_eq!(phase["checks"]["full-strength rumble uploaded"], true);
    assert_eq!(phase["checks"]["rumble played"], false);
    assert_eq!(phase["checks"]["no vibration refusal"], false);
    phase["stderr"] = json!([]);
    inspect_rumble(&mut phase, &[], false, true);
    assert_eq!(
        phase["checks"]
            .as_object()
            .unwrap()
            .values()
            .filter(|&v| v == false)
            .count(),
        4
    );
}

#[test]
fn the_played_effect_must_use_its_own_current_full_strength_upload() {
    let upload = |id, power| {
        json!({
            "kind":"upload", "effect":id, "type":80, "accepted":true, "strong":power, "weak":power,
        })
    };
    let play = |id, power| {
        json!({
            "kind":"play", "effect":id, "count":1, "strong":power, "weak":power,
        })
    };
    let mut rejected = upload(1, 65535);
    rejected["accepted"] = json!(false);
    let mut stopped = play(1, 65535);
    stopped["count"] = json!(0);
    let erased = json!({"kind":"erase", "effect":1});
    let full = upload(1, 65535);
    let played = play(1, 65535);
    let zero = upload(1, 0);
    for (events, expected_play, expected_stop) in [
        // A full upload on one motor and an unrelated weaker play.
        (
            vec![full.clone(), upload(2, 7), play(2, 7), upload(2, 0)],
            false,
            true,
        ),
        (
            vec![played.clone(), full.clone(), zero.clone()],
            false,
            true,
        ),
        (
            vec![full.clone(), upload(1, 7), play(1, 7), zero.clone()],
            false,
            true,
        ),
        (
            vec![full.clone(), erased.clone(), played.clone(), zero.clone()],
            false,
            true,
        ),
        (vec![rejected, played.clone(), zero.clone()], false, true),
        (vec![full.clone(), stopped, zero.clone()], false, false),
        (
            vec![full.clone(), played.clone(), upload(2, 0)],
            true,
            false,
        ),
        (
            vec![full.clone(), played.clone(), erased.clone(), zero.clone()],
            true,
            false,
        ),
        (vec![full, played, zero, erased], true, true),
    ] {
        let log = events
            .into_iter()
            .enumerate()
            .map(|(i, e)| (i as f64, e))
            .collect::<Vec<_>>();
        let mut phase = json!({"checks":{},"stderr":[]});
        inspect_rumble(&mut phase, &log, true, true);
        assert_eq!(phase["checks"]["rumble played"], expected_play, "{log:?}");
        assert_eq!(
            phase["checks"]["pad stopped through SDL before its node closed"], expected_stop,
            "{log:?}"
        );
    }
}
