// SPDX-License-Identifier: GPL-3.0-or-later

//! Accu64's CVR1 console control (`tests/fixtures/libdragon-rdp-coverage`)
//! through `pinch64 cartridge run --render`. Each arm seeds RGBA16 coverage
//! at one pixel, rewrites the existing bytes with one store width, cached
//! writeback or SP DMA, and reads the coverage back through an antialiased
//! image-read draw. The expected halfwords are the matrix Accu64 measured on
//! an original console; see the fixture README.

use super::*;

const ROM: &[u8] = include_bytes!("../fixtures/libdragon-rdp-coverage/rdpcoverage.z64");
const BLEND: u16 = 0xb003;
const REPLACE: u16 = 0xf800;
/// The rewrites, in the guest's arm order within each seed.
const STORES: [&str; 8] = [
    "none",
    "SD",
    "SW",
    "SH",
    "SB high byte",
    "SB low byte",
    "cached SW and writeback",
    "SP DMA",
];
/// Console results for the partial and the full seed.
const CONSOLE: [[u16; 8]; 2] = [
    [
        BLEND, REPLACE, REPLACE, REPLACE, BLEND, BLEND, REPLACE, REPLACE,
    ],
    [
        REPLACE, REPLACE, REPLACE, REPLACE, BLEND, REPLACE, REPLACE, REPLACE,
    ],
];

#[test]
fn coverage_after_a_framebuffer_restore_matches_the_console() {
    let scratch = Scratch::new("coverage-restore");
    let rom = scratch.file("rdpcoverage.z64", ROM);
    let args = [
        "--fields",
        "60",
        "--render",
        "--expansion-pak",
        "--is-viewer",
        "--until-output",
        "CVR1 DONE",
    ];
    let (output, json) = run_json(&rom, &args);
    assert!(output.status.success(), "{json}");
    eprintln!("renderer: {}", json["renderer"]);
    assert!(json["renderer"].is_string());
    assert_eq!(json["halt"], Value::Null);
    assert_eq!(json["is_viewer"]["dropped"], 0);

    let text = json["is_viewer"]["output"].as_str().unwrap();
    let visits: Vec<Vec<(u16, u32)>> = text
        .lines()
        .filter_map(|line| line.strip_prefix("CVR1 "))
        .filter(|rest| *rest != "DONE")
        .enumerate()
        .map(|(visit, rest)| {
            let mut words = rest.split_whitespace();
            assert_eq!(words.next(), Some(visit.to_string().as_str()), "{text}");
            words
                .map(|arm| {
                    let (color, errors) = arm.split_once(':').unwrap();
                    (
                        u16::from_str_radix(color, 16).unwrap(),
                        u32::from_str_radix(errors, 16).unwrap(),
                    )
                })
                .collect()
        })
        .collect();
    assert_eq!(visits.len(), 2, "{text}");
    let mut mismatches = Vec::new();
    for (visit, arms) in visits.iter().enumerate() {
        assert_eq!(arms.len(), 16, "{text}");
        for (arm, &(color, errors)) in arms.iter().enumerate() {
            let (seed, store) = (arm / 8, arm % 8);
            let expected = CONSOLE[seed][store];
            if color != expected || errors != 0 {
                mismatches.push(format!(
                    "visit {visit}, {} seed, {}: {color:04x} with errors {errors:#x}, console {expected:04x}",
                    ["partial", "full"][seed],
                    STORES[store]
                ));
            }
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}
