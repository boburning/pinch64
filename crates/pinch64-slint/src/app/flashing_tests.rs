// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::flashing::tests::{gray, judge_at, on, paint, scene};
use pinch64_player::{DisplaySettings, Frame};

// Assignment times in microseconds, relative to the first retained sample.
// #2053 software control with a gated picture reader. Use the delivered
// fields, including repeats, even when the worker has already moved on.
const PAUSE: &[u64] = &[
    0, 13067, 29743, 47036, 64343, 82095, 97126, 113542, 129763, 146766, 163812, 179807, 198058,
    213316, 229752, 246567, 264078, 279819, 297102, 313880, 329904, 346695, 364748, 383340, 398932,
    413151, 429987, 451453, 900949, 918721, 923765,
];
const NEXT: &[u64] = &[
    1213827, 1230718, 1247736, 1263946, 1280636, 1297433, 1314099, 1330651, 1347664, 1364088,
    1380643, 1397801, 1414045, 1430728, 1447422, 1464454, 1483136, 1497617, 1514561, 1530745,
    1548151,
];
const FAST: &[u64] = &[
    0, 11499, 25832, 37988, 49515, 63559, 76283, 88856, 101561, 115456, 127834, 140543, 154356,
    166988, 179723, 193412, 205929, 220575,
];

const STEP: &[u64] = &[
    0, 16560, 33201, 49912, 66545, 83198, 99892, 116538, 133207, 149868, 166552, 183282, 200662,
    216548, 233217, 249924, 266595, 283804, 299961, 316618, 333290, 349960, 366668, 384072, 400915,
    417632, 434520, 458175, 922077, 992448, 1060570, 1089121, 1101112, 1117104, 1188064, 1254916,
    1300703, 1318789, 1330617, 1342313, 1346718, 1350509, 1361621, 1367681, 1373853, 1378351,
    1418384, 1425779, 1429966, 1432873, 1439508, 1450115, 1457613, 1463776, 1470076, 1475340,
    1477869, 1481636, 1490541, 1500732, 1503237, 1512998, 1517839, 1519584, 1523833, 1525771,
    1529242, 1539220, 1554107, 1571638, 1587043, 1603395, 1620033, 1637021,
];

const HELD: &[u64] = &[
    0, 18775, 32149, 50496, 69962, 88048, 113679, 127419, 133152, 149874, 168556, 179296, 208516,
    250823, 387288, 452939, 485628, 506928, 530673, 599454, 644940, 712105, 735171, 780632, 850967,
    865581, 871705, 875495, 893552, 894933, 898992, 903509, 919503, 922946, 925979, 927580, 931791,
    934249, 936263, 938127, 940645, 942015, 943377,
];

// Ordinary 2 Hz blink after a stall. Keep the first and last assignments
// of each identical run so the gaps at the transitions are preserved.
const BLINK: &[u64] = &[
    0, 689990, 703217, 813574, 817726, 869180, 871544, 913613, 925908, 1158624, 1175469, 1408916,
    1425570, 1660734, 1675516,
];

#[test]
fn flashes_follow_the_assigned_game_image() {
    i_slint_backend_testing::init_no_event_loop();
    // Move the pause one picture later. The last change is now more
    // than 350 ms old on resume, though the hold is only 340 ms.
    let mut later = PAUSE.to_vec();
    later[28..].copy_from_slice(&[468120, 808120, 824787]);
    // A 5 Hz flash slows after field 24. All four pairs still fit
    // inside one second, even with the last changes 168 ms apart.
    let slowing: Vec<u64> = (0..=48)
        .map(|i| {
            if i <= 24 {
                i * 1_000_000 / 60
            } else {
                400_000 + (i - 24) * 28_000
            }
        })
        .collect();
    let off = DisplaySettings::default();
    assert!(!off.soften_flashing);
    for enabled in [false, true] {
        let root = tempfile::tempdir().unwrap();
        if enabled {
            off.toggle_soften_flashing().save(root.path(), off).unwrap();
        }
        let ui = AppWindow::new().unwrap();
        let app = Desktop::connect(
            &ui,
            Startup {
                profile: root.path().to_owned(),
                brand: None,
                game: None,
                portable: false,
                exit_after_game: false,
                fullscreen: false,
                add_on: None,
            },
        )
        .unwrap();
        {
            let desktop = &mut *app.borrow_mut();
            for (name, times) in [
                ("pause", PAUSE),
                ("later", later.as_slice()),
                ("restart", NEXT),
                ("fast", FAST),
                ("step", STEP),
                ("held", HELD),
                ("blink", BLINK),
                ("slowing", slowing.as_slice()),
            ] {
                let mut next = desktop.player.observe(false);
                next.phase = Phase::Home;
                next.frame = FrameUpdate::Clear;
                desktop.assign_picture(&ui, &mut next, |_| Duration::ZERO);
                assert!(desktop.picture.is_none());
                assert!(ui.get_game_image().to_rgba8().is_none());
                next.phase = Phase::Playing;
                let mut shown = Vec::new();
                let mut assigned_at = Vec::new();
                if name == "restart" {
                    // The previous game was cleared before the new one started bright.
                    shown.push(vec![[0; 3]; 160 * 120]);
                    assigned_at.push(Duration::ZERO);
                }
                let field = |i: usize| match name {
                    "blink" => 15 * i.div_ceil(2) - i % 2,
                    "restart" => i + 28,
                    "fast" => 2 * i,
                    // The reader delivered 28 followed by 36.
                    "held" if i > 28 => i + 7,
                    _ => i,
                };
                let pictures = paint(field(times.len()), |n, x, y| match name {
                    "blink" => {
                        if on(n, 2.) {
                            [255; 3]
                        } else {
                            [0; 3]
                        }
                    }
                    "fast" => {
                        if on(n, 10.) {
                            [255, 0, 0]
                        } else {
                            gray(0.2126)
                        }
                    }
                    "step" => gray(match n % 12 {
                        0 => 1.,
                        1..=10 => 0.75,
                        _ => 0.,
                    }),
                    "held" => {
                        if on(n, 5.) {
                            scene(n, x, y)
                        } else {
                            [0; 3]
                        }
                    }
                    _ => {
                        if on(n, if name == "slowing" { 5. } else { 10. }) {
                            [0; 3]
                        } else {
                            [255; 3]
                        }
                    }
                });
                for (i, &us) in times.iter().enumerate() {
                    let n = field(i);
                    if (i == 28 && matches!(name, "pause" | "step")) || (i == 29 && name == "later")
                    {
                        let held = ui.get_game_image();
                        next.phase = Phase::Paused;
                        desktop.assign_picture(&ui, &mut next, |_| panic!("unchanged picture"));
                        assert_eq!(ui.get_game_image(), held);
                        next.phase = Phase::Playing;
                    }
                    let pixels = pictures[n]
                        .iter()
                        .map(|&[r, g, b]| [r, g, b, 255])
                        .collect();
                    next.frame = FrameUpdate::Replace(Frame {
                        field: (n - field(0)) as u64,
                        width: 160,
                        height: 120,
                        pixels,
                        wider: false,
                    });
                    desktop.assign_picture(&ui, &mut next, |_| Duration::from_micros(us));
                    let raw = shown_picture(&desktop.picture, false).unwrap();
                    let assigned = ui.get_game_image().to_rgba8().unwrap();
                    let rgb = |bytes: &[u8]| {
                        bytes
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .map(|p| [p[0], p[1], p[2]])
                            .collect::<Vec<_>>()
                    };
                    assert_eq!(rgb(raw.rgba()), pictures[n]);
                    if !enabled || name == "blink" {
                        assert_eq!(assigned.as_bytes(), raw.rgba());
                    }
                    shown.push(rgb(assigned.as_bytes()));
                    assigned_at.push(Duration::from_micros(us));
                }
                let score = judge_at(&shown, |i| assigned_at[i]);
                if enabled || name == "blink" {
                    assert!(score.iter().all(|&value| value <= 3), "{name} {score:?}");
                } else {
                    // A count of pictures alone cannot distinguish this slow control.
                    let slow = judge_at(&shown, |i| Duration::from_millis(i as u64 * 250));
                    assert!(slow.iter().all(|&value| value <= 3));
                    assert!(score[usize::from(name == "fast")] > 3, "{name} {score:?}");
                }
            }
        }
        Desktop::finish(app).unwrap();
    }
}
