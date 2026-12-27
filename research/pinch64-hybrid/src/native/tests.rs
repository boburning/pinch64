// SPDX-License-Identifier: GPL-3.0-or-later

use super::{Function, LONGEST};

#[test]
fn only_the_planners_relocation_fields_are_accepted() {
    // R_MIPS_LO16 applies to loads, stores, ADDIU and ORI. HI16 applies
    // to LUI. R_MIPS_26 applies to J and JAL. A 32-bit fixup knows no bits.
    for op in 0..64_u32 {
        let half = matches!(
            op,
            0x09 | 0x0d | 0x0f | 0x1a | 0x1b | 0x20
                ..=0x2e | 0x31 | 0x35 | 0x37 | 0x39 | 0x3d | 0x3f
        );
        for (suffix, accepted) in [
            ("", true),
            ("h", half),
            ("j", op == 2 || op == 3),
            ("x", true),
        ] {
            let line = format!("80000000 {:08x}{suffix}", op << 26 | 0x1234);
            let function = Function::from_line(&line);
            assert_eq!(function.is_some(), accepted, "{line}");
            if let Some(function) = function {
                assert_eq!(function.to_line(), line);
            }
        }
    }
}

#[test]
fn a_transfer_at_the_split_keeps_its_slot() {
    let mut words = vec!["00000000"; LONGEST - 1];
    words.extend(["0c000004j", "24020001", "03e00008", "00000000"]);
    let function = Function::from_line(&format!("80000000 {}", words.join(","))).unwrap();
    let parts = function.split();
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0].len(), 1023);
    assert_eq!(
        parts[1].to_line(),
        "80000ffc 0c000004j,24020001,03e00008,00000000"
    );
}

#[test]
fn use_only_whole_kseg0_functions() {
    for (line, expected) in [
        ("7ffffffc 00000000,00000000", false),
        ("80000000 00000000", true),
        ("9ffffffc 00000000", true),
        ("9ffffffc 00000000,00000000", false),
        ("a0000000 00000000", false),
        ("fffffffc 00000000", false),
    ] {
        assert_eq!(
            Function::from_line(line).unwrap().in_kseg0(),
            expected,
            "{line}"
        );
    }
}
