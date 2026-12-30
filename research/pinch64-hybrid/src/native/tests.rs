// SPDX-License-Identifier: GPL-3.0-or-later

use super::{Fetch, Function, LONGEST};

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
    // The new part crosses a page. All 26 target bits can change,
    // including the two in the first byte. Every slot bit is fixed.
    let tail = &parts[1];
    assert_eq!(tail.physical(), 0xffc..0x100c);
    let mut live = [
        0x0f, 0xff, 0xff, 0xff, 0x24, 2, 0, 1, 3, 0xe0, 0, 8, 0, 0, 0, 0,
    ];
    assert!(tail.matches(&live));
    assert!(!tail.matches(&live[..15]));
    live[7] ^= 1;
    assert!(!tail.matches(&live));
}

#[test]
fn use_only_functions_wholly_direct_or_wholly_mapped() {
    for (line, direct, mapped) in [
        ("00000000 00000000", false, true),
        ("7ffffff8 00000000", false, true),
        ("7ffffffc 00000000", false, false),
        ("7ffffffc 00000000,00000000", false, false),
        ("80000000 00000000", true, false),
        ("9ffffffc 00000000", true, false),
        ("9ffffffc 00000000,00000000", false, false),
        ("a0000000 00000000", true, false),
        ("a07ffffc 00000000", true, false),
        ("a07ffffc 00000000,00000000", false, false),
        ("a4000040 00000000", false, false),
        ("bffffffc 00000000,00000000", false, false),
        ("c0000000 00000000", false, true),
        ("fffffffc 00000000", false, true),
    ] {
        let function = Function::from_line(line).unwrap();
        assert_eq!(
            (function.fetch() == Ok(Fetch::Direct), function.mapped()),
            (direct, mapped),
            "{line}"
        );
    }
}

#[test]
fn a_mapped_function_ends_a_part_with_each_page() {
    // JAL is the last word of its page and keeps no slot there.
    let line = "00401ff8 24020001,0c100000,24020002,03e00008,00000000";
    let parts = Function::from_line(line).unwrap().split();
    let lines: Vec<_> = parts.iter().map(Function::to_line).collect();
    assert_eq!(
        lines,
        [
            "00401ff8 24020001,0c100000",
            "00402000 24020002,03e00008,00000000"
        ]
    );
    assert_eq!(parts[0].in_page(), 0xff8..0x1000);
    assert_eq!(parts[1].in_page(), 0..12);
    let long = format!("00401004 {}", vec!["00000000"; 2048].join(","));
    let parts = Function::from_line(&long).unwrap().split();
    let lengths: Vec<_> = parts.iter().map(Function::len).collect();
    assert_eq!(lengths, [1023, 1024, 1]);
}

// Run these same generated functions on the Arm64 builder without the
// x86-only research RSP. The probe only sees these authored plans.
#[test]
fn whole_functions_match_the_interpreter_at_retirement() {
    use std::fmt::Write;
    use std::fs;
    use std::os::unix::fs::DirBuilderExt;
    use std::process::Command;

    let mut code = String::new();
    for (name, line) in [
        ("likely", "80000400 04120002,24020007"), // BLTZALL zero
        ("unaligned_slot", "80000400 0c000110,8c220001"), // JAL, LW
        (
            "looping",
            "80000400 24020003,2442ffff,1440fffe,24630001,0000000d",
        ),
        (
            "rewrite_edge",
            "80000400 10000001,ac220008,24040007,0000000d",
        ),
        ("rewrite_slot", "80000400 24030001,1000fefd,ac220000"),
        ("refused_block", "80000400 2404000a,0c000110,8c220001"),
        ("relocated", "80000400 08000000j,00000000"),
        ("back", "80000400 1000fefe,24020007"),
        ("back_slot", "80000400 1000fefe,40024800"),
        ("back_block", "80000400 24030001,1000fefd,24020007"),
        ("fp", "80000400 24030001,45030002,24020007"), // BC1TL
        ("indirect", "80000400 01003809,00e01025"),    // JALR r7,r8
        (
            "mem",
            "80000ff8 8c220000h,24430001,ac230008h,8c24000c,0000000c",
        ),
        ("page_end", "80000ffc 8c220004,24430001,0000000c"),
        ("invalidate", "80000400 00000000,bc300000,24020001,0000000c"),
        ("rewrite", "80000400 ac220004,8c230008,0000000c"),
        ("unknown", "80000400 24040001,00000000x"),
        ("cut", "80000400 0c000110"),
        // MFC0 v0,Status. MTC0 v1,Status. ADDIU.
        ("status", "80000400 40026000,40836000,24040007"),
        // MFC0, then four ADDIUs: the first of them fills the line.
        (
            "status_first",
            "80000400 40026000,24040007,24050001,24060001,24070001",
        ),
        ("status_slot", "80000400 0c000110,40026000"), // JAL, MFC0
        ("count", "80000400 40024800,24040007"),       // MFC0 v0,Count
    ] {
        let f = Function::from_line(line).unwrap();
        assert_eq!(f.fetch(), Ok(Fetch::Direct));
        f.write_c(&format!("run_{name}"), &mut code);
        writeln!(
            code,
            "static const Guest {name} = {{run_{name}, {:#x}u, {}, (const u32[]){{",
            f.start,
            f.len()
        )
        .unwrap();
        for w in &f.words {
            writeln!(code, "{:#010x}u,", w.bits).unwrap();
        }
        writeln!(code, "}}}};").unwrap();
    }

    let dir = std::env::current_exe()
        .unwrap()
        .with_extension(format!("retirement-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let result = (|| -> std::io::Result<_> {
        fs::write(dir.join("functions.h"), code)?;
        fs::write(dir.join("sem.h"), include_bytes!("../../csrc/sem.h"))?;
        fs::write(dir.join("native.h"), include_bytes!("../../csrc/native.h"))?;
        fs::write(dir.join("interp.c"), include_bytes!("../../csrc/interp.c"))?;
        fs::write(dir.join("probe.c"), include_bytes!("tests/retirement.c"))?;
        let status = Command::new("clang")
            .current_dir(&dir)
            .env("TMPDIR", ".")
            .args([
                "-O2",
                "-ffp-contract=off",
                "-fno-math-errno",
                "-fno-strict-aliasing",
                "probe.c",
                "interp.c",
                "-lm",
                "-o",
                "probe",
            ])
            .status()?;
        if !status.success() {
            return Err(std::io::Error::other(format!(
                "compiling the probe: {status}"
            )));
        }
        Command::new(dir.join("probe")).current_dir(&dir).status()
    })();
    fs::remove_dir_all(&dir).unwrap();
    assert!(result.unwrap().success());
}
