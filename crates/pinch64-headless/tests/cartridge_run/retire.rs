// SPDX-License-Identifier: GPL-3.0-or-later

//! `cartridge run --retire-record` and its reader `tools/bench/map_share.py`.
//!
//! The guest is the listing in [`code`]. It fills the framebuffer, starts
//! the VI with an interrupt at line 2 and then counts those interrupts by
//! polling MI_INTR, with CPU interrupts off. On the fourth to the seventh
//! it does one frame of work: three calls of `F1`, one of `F2`, a PI DMA
//! of sixteen bytes to RDRAM 0x2000 and a call of what it loaded there.
//! Even frames load overlay A and odd frames load overlay B, over the same
//! address. After the seventh it idles. One of the calls of `F1` is
//! unlinked in the image: its target field is zero there, and the setup
//! stores the linked `jal` to RAM, as a loader applies an `R_MIPS_26`.
//!
//! A request holds at most one VI interrupt, so the fourth cannot come
//! before request 3, and the third cannot come before request 2. A
//! record from request 2 on therefore holds all four frames of work. The
//! setup is over before the first interrupt is seen, and the test finds
//! none of its words in the record. Every expected count below follows
//! from the listing and that rule. None comes from a Pinch64 run.

use super::state::{fields, refused};
use super::*;

/// The payload word at `index`, as a KSEG0 address.
const fn at(index: u32) -> u32 {
    0x8000_0000 + SEGMENT + 4 * index
}

const FRAME: u32 = 56;
const WORK: u32 = 67;
const IDLE_AT: u32 = 89;
const F1: u32 = 91;
const F2: u32 = 94;
const DMA: u32 = 98;
const END: u32 = 112;
/// The third call of F1. The image holds `jal 0` there, as an unlinked
/// object does, and the guest stores the linked word before it runs.
const LINKED: u32 = 71;
const UNLINKED: u32 = 0x0c00_0000;
/// Where the overlays run, and where the image holds them.
const OVERLAY: u32 = 0x8000_2000;
const A_ROM: u32 = 0x1000 + RDP_LIST - SEGMENT;
const B_ROM: u32 = A_ROM + 16;
const JR_RA: u32 = 0x03e0_0008;
/// `v0 = 1`, in three words and one of padding that never runs.
const A: [u32; 4] = [0x2402_0001, JR_RA, 0, 0];
/// `a1 = 2`, `a1 += 3`, in four words.
const B: [u32; 4] = [0x3405_0002, 0x24a5_0003, JR_RA, 0];
/// The first counted request and the request count of the control runs.
const FROM: &str = "2";
const REQUESTS: &str = "12";

fn code() -> Vec<u32> {
    let mut code = cpu_fill_green(); //  0: a store loop
    code.extend(video()); //  9: the VI, leaving t0 at its base
    code.extend(store(0x0c, 2)); // 46: VI_V_INTR = 2
    // 49: lui t0, $a000, then store the linked call over the word that
    // the image holds unlinked. No line of that word is cached yet.
    code.push(0x3c08_a000);
    code.extend(store(at(LINKED) & 0xffff, jal(at(F1))));
    code.extend([
        0x3c0f_8000,         //  53: lui t7, $8000
        0x35ef_2000,         //  54: ori t7, t7, $2000 (the overlay)
        0x3410_0000,         //  55: ori s0, zero, 0 (frames seen)
        0x3c08_a430,         //  56: frame: lui t0, MI
        0x8d09_0008,         //  57: poll: lw t1, MI_INTR
        0x3129_0008,         //  58: andi t1, t1, 8 (VI)
        0x1120_fffd,         //  59: beq t1, zero, poll
        0,                   //  60
        0x3c08_a440,         //  61: lui t0, VI
        0xad00_0010,         //  62: sw zero, VI_V_CURRENT (clears the interrupt)
        0x2610_0001,         //  63: addiu s0, s0, 1
        0x2e09_0004,         //  64: sltiu t1, s0, 4
        0x1520_fff6,         //  65: bne t1, zero, frame
        0,                   //  66
        jal(at(F1)),         //  67
        0,                   //  68
        jal(at(F1)),         //  69
        0,                   //  70
        jal(at(F1)),         //  71
        0,                   //  72
        jal(at(F2)),         //  73
        0,                   //  74
        0x3209_0001,         //  75: andi t1, s0, 1
        0x1520_0003,         //  76: bne t1, zero, odd
        0x3c04_1000,         //  77: lui a0, $1000 (the cartridge)
        0x1000_0002,         //  78: beq zero, zero, load
        0x3484_0000 | A_ROM, //  79: ori a0, a0, A
        0x3484_0000 | B_ROM, //  80: odd: ori a0, a0, B
        jal(at(DMA)),        //  81: load
        0,                   //  82
        0xbdf0_0000,         //  83: cache Hit_Invalidate_I, 0(t7)
        0x01e0_f809,         //  84: jalr ra, t7
        0,                   //  85
        0x2e09_0007,         //  86: sltiu t1, s0, 7
        0x1520_ffe0,         //  87: bne t1, zero, frame
        0,                   //  88
        0x1000_ffff,         //  89: idle: beq zero, zero, idle
        0,                   //  90
        0x2442_0001,         //  91: F1: addiu v0, v0, 1
        JR_RA,               //  92
        0,                   //  93
        0x2463_0001,         //  94: F2: addiu v1, v1, 1
        0x2463_0001,         //  95: addiu v1, v1, 1
        JR_RA,               //  96
        0,                   //  97
        0x3c0c_a460,         //  98: DMA: lui t4, PI
        0x240d_2000,         //  99: addiu t5, zero, $2000
        0xad8d_0000,         // 100: sw t5, PI_DRAM_ADDR
        0xad84_0004,         // 101: sw a0, PI_CART_ADDR
        0x240d_000f,         // 102: addiu t5, zero, 15
        0xad8d_000c,         // 103: sw t5, PI_WR_LEN (16 bytes into RDRAM)
        0x8d8e_0010,         // 104: wait: lw t6, PI_STATUS
        0x31ce_0003,         // 105: andi t6, t6, 3 (DMA or I/O busy)
        0x15c0_fffd,         // 106: bne t6, zero, wait
        0,                   // 107
        0x240d_0002,         // 108: addiu t5, zero, 2
        0xad8d_0010,         // 109: sw t5, PI_STATUS (clears the interrupt)
        JR_RA,               // 110
        0,                   // 111
    ]);
    assert_eq!(code.len() as u32, END);
    assert_eq!(code[FRAME as usize], 0x3c08_a430);
    assert_eq!(code[IDLE_AT as usize], 0x1000_ffff);
    code
}

fn control_image() -> Vec<u8> {
    let code = code();
    assert_eq!(code[LINKED as usize], jal(at(F1)));
    let mut rom = image(&code, &[A, B].concat());
    let unlinked = (0x1000 + 4 * LINKED) as usize;
    rom[unlinked..unlinked + 4].copy_from_slice(&UNLINKED.to_be_bytes());
    let word = |offset: u32| {
        let offset = offset as usize;
        u32::from_be_bytes(rom[offset..offset + 4].try_into().unwrap())
    };
    assert_eq!([word(A_ROM), word(B_ROM)], [A[0], B[0]]);
    rom
}

/// The retirements that the listing fixes for a record from request 2:
/// `(address, word, count)` for every word outside the three waits and
/// the frame's bookkeeping.
fn fixed() -> Vec<(u32, u32, u64)> {
    let code = code();
    let listed = |index: u32, count: u64| (at(index), code[index as usize], count);
    let mut fixed = Vec::new();
    // Four frames of work. Words 78 and 79 run on the two even frames
    // and word 80 on the two odd ones.
    fixed.extend(
        (WORK..IDLE_AT).map(|index| listed(index, if (78..=80).contains(&index) { 2 } else { 4 })),
    );
    // Three calls of F1 in each frame, and one of F2.
    fixed.extend((F1..F2).map(|index| listed(index, 12)));
    fixed.extend((F2..DMA).map(|index| listed(index, 4)));
    // One DMA in each frame, without its wait.
    let waiting = |index: &u32| (104..=107).contains(index);
    fixed.extend(
        (DMA..END)
            .filter(|index| !waiting(index))
            .map(|index| listed(index, 4)),
    );
    // Each overlay is called on two frames. The padding of A never runs.
    fixed.extend((0..3).map(|index| (OVERLAY + 4 * index, A[index as usize], 2)));
    fixed.extend((0..4).map(|index| (OVERLAY + 4 * index, B[index as usize], 2)));
    fixed.sort_unstable();
    fixed
}

/// By hand from [`fixed`]: 82 in the frame's work, 36 in F1, 16 in F2,
/// 40 in the DMA routine, 6 in overlay A and 8 in overlay B.
const FIXED: u64 = 82 + F1_RETIRED + F2_RETIRED + 40 + 6 + B_RETIRED;
const F1_RETIRED: u64 = 12 * 3;
const F2_RETIRED: u64 = 4 * 4;
const B_RETIRED: u64 = 2 * 4;

struct Record {
    json: Value,
    instructions: Vec<(u32, u32, u64)>,
    call_targets: Vec<(u32, u32)>,
    retired: u64,
}

fn number(value: &Value) -> u64 {
    value
        .as_u64()
        .unwrap_or_else(|| panic!("not a number: {value}"))
}

fn read_record(path: &Path) -> Record {
    let json: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let rows = |name: &str| -> Vec<Vec<u64>> {
        json[name]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row.as_array().unwrap().iter().map(number).collect())
            .collect()
    };
    Record {
        instructions: rows("instructions")
            .iter()
            .map(|row| (row[0] as u32, row[1] as u32, row[2]))
            .collect(),
        call_targets: rows("call_targets")
            .iter()
            .map(|row| (row[0] as u32, row[1] as u32))
            .collect(),
        retired: number(&json["retired"]),
        json,
    }
}

/// Run the control guest with a record from request 2 and `extra`.
fn record_control(scratch: &Scratch, name: &str, extra: &[&str]) -> (PathBuf, Value, Record) {
    let rom = scratch.file(&format!("{name}.z64"), &control_image());
    let file = scratch.0.join(format!("{name}.retire.json"));
    let options = [
        &[
            "--fields",
            REQUESTS,
            "--retire-from",
            FROM,
            "--retire-record",
        ][..],
        &[file.to_str().unwrap()],
        extra,
    ]
    .concat();
    let (output, report) = run_json(&rom, &options);
    assert!(output.status.success(), "{report}");
    let record = read_record(&file);
    (file, report, record)
}

/// A map of `functions`, each `(section, name, first word, end word)`,
/// and `relocs`, each `(section, type, word)`. Section 0 is the payload,
/// 1 is overlay A and 2 is overlay B.
fn map(functions: &[(u32, &str, u32, u32)], relocs: &[(u32, &str, u32)]) -> String {
    let sections = [
        ("payload", 0x1000, at(0), 4 * END),
        ("overlay_a", A_ROM, OVERLAY, 16),
        ("overlay_b", B_ROM, OVERLAY, 16),
    ];
    let mut text = String::from("# An authored guest: none of this is a game's.\n");
    for (index, (name, rom, vram, size)) in sections.into_iter().enumerate() {
        let inside: Vec<_> = functions
            .iter()
            .filter(|function| function.0 == index as u32)
            .collect();
        if inside.is_empty() {
            continue;
        }
        let address = |word: u32| {
            if index == 0 {
                at(word)
            } else {
                OVERLAY + 4 * word
            }
        };
        text += &format!(
            "\n[[section]]\nname = \"{name}\"\nrom = 0x{rom:08X}\nvram = 0x{vram:08X}\nsize = 0x{size:X}\n\nrelocs = [\n"
        );
        for (_, kind, word) in relocs.iter().filter(|reloc| reloc.0 == index as u32) {
            text += &format!(
                "    {{ type = \"{kind}\", vram = 0x{:08X}, target_vram = 0x{:08X} }},\n",
                address(*word),
                at(F1)
            );
        }
        text += "]\n\nfunctions = [\n";
        for (_, name, first, end) in inside {
            let start = address(*first);
            text += &format!(
                "    {{ name = \"{name}\", vram = 0x{start:08X}, size = 0x{:X} }},\n",
                4 * (end - first)
            );
        }
        text += "]\n";
    }
    text
}

const COMPLETE: [(u32, &str, u32, u32); 6] = [
    (0, "main", 0, F1),
    (0, "f1", F1, F2),
    (0, "f2", F2, DMA),
    (0, "dma", DMA, END),
    (1, "a", 0, 3),
    (2, "b", 0, 4),
];

/// Run the reader: its exit status and what it printed, or `None` where
/// there is no python3 to run it with.
fn map_share(options: &[&str], files: [&Path; 3]) -> Option<(i32, Value)> {
    let tool = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/bench/map_share.py");
    assert!(tool.is_file(), "{}", tool.display());
    let output = Command::new("python3")
        .args(["-I", "-B"])
        .arg(&tool)
        .args(options)
        .args(files)
        .output();
    let output = match output {
        Ok(output) => output,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            assert!(
                std::env::var_os("CI").is_none(),
                "python3 is needed to run tools/bench/map_share.py"
            );
            eprintln!("SKIPPED: no python3 to run tools/bench/map_share.py with");
            return None;
        }
        Err(error) => panic!("python3: {error}"),
    };
    let errors = String::from_utf8(output.stderr).unwrap();
    assert!(errors.is_empty(), "{options:?}: {errors}");
    let printed = serde_json::from_slice(&output.stdout).unwrap();
    Some((output.status.code().expect("an exit status"), printed))
}

/// `inside / retired` in lowest terms, as the reader prints it.
fn fraction(inside: u64, retired: u64) -> String {
    let (mut a, mut b) = (inside, retired);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    format!("{}/{}", inside / a, retired / a)
}

#[test]
fn the_retire_record_counts_the_listing_and_the_reader_scores_each_map() {
    let scratch = Scratch::new("retire-control");
    let (file, report, record) = record_control(&scratch, "control", &[]);
    let rom = scratch.0.join("control.z64");
    let image = control_image();
    let code = code();

    // The file and the report's summary of it.
    for (member, expected) in [
        ("format", serde_json::json!("pinch64-retire-record")),
        ("version", serde_json::json!(2)),
        ("cartridge_sha256", serde_json::json!(sha256_hex(&image))),
        ("from_request", serde_json::json!(2)),
        ("requests", serde_json::json!(10)),
    ] {
        assert_eq!(record.json[member], expected, "{member}");
    }
    assert_eq!(
        record.json.as_object().unwrap().len(),
        10,
        "{}",
        record.json
    );
    let idle_skipped = number(&record.json["idle_skipped"]);
    assert_eq!(
        report["retire_record"],
        serde_json::json!({
            "from_request": 2,
            "requests": 10,
            "retired": record.retired,
            "idle_skipped": idle_skipped,
            "instructions": record.instructions.len(),
            "call_targets": record.call_targets.len(),
            "written": true,
        })
    );
    assert_eq!(fields(&report).len(), 12);

    // Every word outside the waits and the bookkeeping, by hand.
    let variable = |pc: u32| {
        let index = pc.wrapping_sub(at(0)) / 4;
        (FRAME..WORK).contains(&index)
            || (IDLE_AT..F1).contains(&index)
            || (104..=107).contains(&index)
    };
    let found: Vec<_> = record
        .instructions
        .iter()
        .copied()
        .filter(|entry| !variable(entry.0))
        .collect();
    assert_eq!(found, fixed());
    assert_eq!(found.iter().map(|entry| entry.2).sum::<u64>(), FIXED);
    assert_eq!(FIXED, 188);
    // The rest are those words as the listing has them. The bookkeeping
    // of a frame is counted for the third frame on, and for the second
    // where its interrupt came in request 2. The frame's first word then
    // runs once less, as the seventh frame does not return to it.
    let count = |index: u32| {
        let found: Vec<_> = record
            .instructions
            .iter()
            .filter(|entry| entry.0 == at(index))
            .collect();
        assert_eq!(found.len(), 1, "word {index}");
        assert_eq!(found[0].1, code[index as usize], "word {index}");
        found[0].2
    };
    let frames = count(61);
    assert!((5..=6).contains(&frames), "{frames}");
    for index in 62..WORK {
        assert_eq!(count(index), frames, "word {index}");
    }
    assert_eq!(count(FRAME), frames - 1);
    // Each wait runs once at least for every time it was entered, and
    // its words stay together. The idle loop is entered once.
    for (first, entered) in [(57, frames), (104, 4)] {
        let laps = count(first);
        assert!(laps >= entered, "word {first}: {laps}");
        for index in first + 1..first + 4 {
            assert!(count(index).abs_diff(laps) <= 1, "word {index}");
        }
    }
    assert!(count(IDLE_AT) >= 1 && count(IDLE_AT + 1) >= 1);
    let waits: u64 = [57, 58, 59, 60, 104, 105, 106, 107, IDLE_AT, IDLE_AT + 1]
        .into_iter()
        .map(count)
        .sum();
    assert_eq!(record.retired, FIXED + 7 * frames - 1 + waits);
    assert_eq!(
        record.instructions.len(),
        fixed().len() + (WORK - FRAME) as usize + 2 + 4
    );
    // The machine still passed most idle laps at once. Those are in the
    // count beside the record, and not in the record.
    assert!(
        idle_skipped > count(IDLE_AT) + count(IDLE_AT + 1),
        "{idle_skipped}"
    );
    // `idle` places them: in ascending order, at addresses of the waits
    // and the idle loop, and mostly at the idle loop's branch.
    let idle: Vec<(u64, u64)> = record.json["idle"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| (number(&entry[0]), number(&entry[1])))
        .collect();
    assert!(
        idle.windows(2).all(|pair| pair[0].0 < pair[1].0),
        "{idle:?}"
    );
    assert_eq!(idle.iter().map(|entry| entry.1).sum::<u64>(), idle_skipped);
    for &(pc, passed) in &idle {
        assert!(passed > 0);
        assert!(
            [57, 58, 59, 60, 104, 105, 106, 107, IDLE_AT, IDLE_AT + 1]
                .iter()
                .any(|&index| u64::from(at(index)) == pc),
            "{pc:#x}"
        );
    }
    let at_branch = idle.iter().find(|entry| entry.0 == u64::from(at(IDLE_AT)));
    assert!(
        at_branch.is_some_and(|entry| entry.1 * 2 > idle_skipped),
        "{idle:?}"
    );

    // Every call went to F1, F2, the DMA routine or an overlay. The
    // overlay's address is a target under both of its first words.
    let mut targets = vec![
        (at(F1), code[F1 as usize]),
        (at(F2), code[F2 as usize]),
        (at(DMA), code[DMA as usize]),
        (OVERLAY, A[0]),
        (OVERLAY, B[0]),
    ];
    targets.sort_unstable();
    assert_eq!(record.call_targets, targets);

    // The reader, on maps of this image.
    let retired = record.retired;
    let merged = [
        (0, "main", 0, F1),
        (0, "f1_and_f2", F1, DMA),
        (0, "dma", DMA, END),
        (1, "a", 0, 3),
        (2, "b", 0, 4),
    ];
    let without_f2 = [
        COMPLETE[0],
        COMPLETE[1],
        COMPLETE[3],
        COMPLETE[4],
        COMPLETE[5],
    ];
    // The relocation that the guest applied: a `jal` whose target field
    // differs between the image and RAM. It retired once in each frame.
    let linked = [(0, "R_MIPS_26", LINKED)];
    let linked_retired = 4;
    // A full-word relocation on each word of overlay A's function.
    let full_words = [
        linked[0],
        (1, "R_MIPS_32", 0),
        (1, "R_MIPS_32", 1),
        (1, "R_MIPS_32", 2),
    ];
    // (map, its functions, reached and excluded functions, then the
    // retirements: through a relocation, uncovered, other bytes, under
    // an unverified relocation, inside excluded functions)
    type Case<'a> = (
        &'a str,
        &'a [(u32, &'a str, u32, u32)],
        String,
        [u64; 2],
        [u64; 5],
    );
    let cases: [Case; 8] = [
        (
            "complete",
            &COMPLETE,
            map(&COMPLETE, &linked),
            [6, 0],
            [linked_retired, 0, 0, 0, 0],
        ),
        // Without F2, its sixteen retirements have no function.
        (
            "no-f2",
            &without_f2,
            map(&without_f2, &linked),
            [5, 0],
            [linked_retired, F2_RETIRED, 0, 0, 0],
        ),
        // Without overlay B, function `a` covers three of B's four
        // addresses with other bytes, twice each, and nothing covers
        // the fourth.
        (
            "first-overlay",
            &COMPLETE[..5],
            map(&COMPLETE[..5], &linked),
            [5, 0],
            [linked_retired, 2, 6, 0, 0],
        ),
        // F2's first instruction is a call target inside the merged
        // function, which then counts for nothing.
        (
            "merged",
            &merged,
            map(&merged, &linked),
            [5, 1],
            [linked_retired, 0, 0, 0, F1_RETIRED + F2_RETIRED],
        ),
        // Without the relocation the linked call is not the image's word.
        (
            "no-relocation",
            &COMPLETE,
            map(&COMPLETE, &[]),
            [6, 0],
            [0, 0, linked_retired, 0, 0],
        ),
        // A full-word relocation there verifies nothing, and a
        // relocation of an address half is not for a `jal`.
        (
            "full-word",
            &COMPLETE,
            map(&COMPLETE, &[(0, "R_MIPS_32", LINKED)]),
            [6, 0],
            [0, 0, 0, linked_retired, 0],
        ),
        (
            "wrong-kind",
            &COMPLETE,
            map(&COMPLETE, &[(0, "R_MIPS_LO16", LINKED)]),
            [6, 0],
            [0, 0, 0, linked_retired, 0],
        ),
        // The wrong overlay under full-word relocations: the map names
        // overlay A alone and covers its function with `R_MIPS_32`.
        // Neither overlay's words there are credited: six retirements
        // each. Nothing covers B's fourth word.
        (
            "wrong-overlay",
            &COMPLETE[..5],
            map(&COMPLETE[..5], &full_words),
            [4, 0],
            [linked_retired, 2, 0, 12, 0],
        ),
    ];
    for (name, listed, text, [reached, excluded], placed) in cases {
        let [masked, uncovered, other, unverified, lost] = placed;
        let map_file = scratch.file(&format!("{name}.toml"), text.as_bytes());
        let files = [file.as_path(), map_file.as_path(), rom.as_path()];
        let Some((status, share)) = map_share(&[], files) else {
            return;
        };
        let inside = retired - uncovered - other - unverified - lost;
        let passes = inside * 100 >= 95 * retired;
        // Every idle lap was passed in the boot code's waits or its idle
        // loop, which each map holds whole.
        let with_idle = (inside + idle_skipped) * 100 >= 95 * (retired + idle_skipped);
        let mut sizes: Vec<_> = listed.iter().map(|f| 4 * (f.3 - f.2)).collect();
        sizes.sort_unstable();
        assert_eq!(status, i32::from(!passes), "{name}: {share}");
        assert_eq!(
            share,
            serde_json::json!({
                "format": "pinch64-map-share",
                "version": 2,
                "verdict": if passes { "pass" } else { "fail" },
                "threshold_percent": "95",
                "retired": retired,
                "inside": inside,
                "inside_masked": masked,
                "share": fraction(inside, retired),
                "share_percent": percent(inside, retired),
                "share_exact": fraction(inside - masked, retired),
                "share_exact_percent": percent(inside - masked, retired),
                "masked_changes_verdict": passes != ((inside - masked) * 100 >= retired * 95),
                "share_with_idle": fraction(inside + idle_skipped, retired + idle_skipped),
                "share_with_idle_percent": percent(inside + idle_skipped, retired + idle_skipped),
                "idle_changes_verdict": passes != with_idle,
                "outside": {
                    "uncovered": uncovered,
                    "other_bytes": other,
                    "relocation_unverified": unverified,
                    "excluded": lost,
                },
                "idle_skipped": idle_skipped,
                "idle_inside": idle_skipped,
                "idle_placed": true,
                "from_request": 2,
                "requests": 10,
                "functions": {
                    "mapped": listed.len(),
                    "reached": reached,
                    "excluded": excluded,
                    "smallest_bytes": sizes[0],
                    // The lower of the two middle sizes.
                    "median_bytes": sizes[(sizes.len() - 1) / 2],
                },
                "call_targets": 5,
                "image": "cartridge",
            }),
            "{name}"
        );
        // Anything short of all of it fails a threshold of 100.
        let (status, share) = map_share(&["--threshold", "100"], files).unwrap();
        assert_eq!(status, i32::from(inside != retired), "{name}: {share}");
    }
    // The idle laps that were passed outnumber the retirements here.
    // Placed inside every map, they lift each share with them.
    assert!(idle_skipped > retired);

    // Another image than the one the run loaded is not scored.
    let mut other = image.clone();
    other.push(0);
    let other = scratch.file("other.z64", &other);
    let map_file = scratch.0.join("complete.toml");
    let files = [file.as_path(), map_file.as_path(), other.as_path()];
    let (status, share) = map_share(&[], files).unwrap();
    assert_eq!(status, 3, "{share}");
    assert_eq!(share["verdict"], "unscored");
    assert_eq!(share["image"], "other");
    assert_eq!(share["inside"], retired);
    let (status, share) = map_share(&["--derived-image"], files).unwrap();
    assert_eq!(status, 0, "{share}");
    assert_eq!(share["verdict"], "pass");
    assert_eq!(share["image"], "derived, unverified");
}

/// `inside * 100 / total`, rounded down to four places.
fn percent(inside: u64, total: u64) -> String {
    let scaled = inside * 1_000_000 / total;
    format!("{}.{:04}", scaled / 10_000, scaled % 10_000)
}

/// The report without what only `--retire-record` adds.
fn plain(mut report: Value) -> Value {
    report.as_object_mut().unwrap().remove("retire_record");
    report
}

/// Run `image` with `options`, without a record and with one from
/// request `from`, and expect the same report: every field and digest.
fn same_report(
    scratch: &Scratch,
    name: &str,
    image: &[u8],
    options: &[&str],
    from: &str,
) -> Record {
    let rom = scratch.file(&format!("{name}.z64"), image);
    let (output, without) = run_json(&rom, options);
    assert!(output.status.success(), "{name}: {without}");
    assert!(without.get("retire_record").is_none(), "{name}");
    let file = scratch.0.join(format!("{name}.retire.json"));
    let recording = [
        "--retire-record",
        file.to_str().unwrap(),
        "--retire-from",
        from,
    ];
    let (output, with) = run_json(&rom, &[options, &recording[..]].concat());
    assert!(output.status.success(), "{name}: {with}");
    assert!(with["state_digest"].is_string(), "{name}: {with}");
    assert!(!fields(&with).is_empty(), "{name}");
    assert_eq!(plain(with), without, "{name}");
    read_record(&file)
}

#[test]
fn recording_changes_no_field_of_the_report_and_no_digest() {
    let scratch = Scratch::new("retire-same");
    let script = scratch.file("a.script", b"0 0x8000 0 0\n3 0x0000 0 0\n");
    let script = script.to_str().unwrap();
    let control = control_image();
    // From the first request the record holds the boot too: the store
    // loop of the green fill runs 76,800 times, three words each.
    let record = same_report(&scratch, "boot", &control, &["--fields", "6"], "0");
    for index in 5..8 {
        let found: Vec<_> = record
            .instructions
            .iter()
            .filter(|entry| entry.0 == at(index))
            .collect();
        assert_eq!(found.len(), 1, "word {index}");
        assert_eq!(found[0].2, 640 * 240 * 2 / 4, "word {index}");
    }
    assert_eq!(record.json["requests"], 6);
    // With a controller script, and with per-field diagnostics.
    let record = same_report(
        &scratch,
        "input",
        &control,
        &["--fields", REQUESTS, "--input", script, "--input-digest"],
        FROM,
    );
    assert_eq!(
        record
            .instructions
            .iter()
            .filter(|entry| entry.0 == at(F1))
            .map(|entry| entry.2)
            .collect::<Vec<_>>(),
        [12]
    );
    // A restore keeps what was counted before it. The fourth and fifth
    // frames come before the roundtrip, and all four are in the record.
    let restored = same_report(
        &scratch,
        "exceptions",
        &control,
        &[
            "--fields",
            "8",
            "--cpu-exceptions",
            "--roundtrip-after",
            "4",
        ],
        "3",
    );
    let straight = same_report(&scratch, "straight", &control, &["--fields", "8"], "3");
    let fixed_part = |record: &Record| -> Vec<_> {
        let fixed = fixed();
        let known =
            |entry: &(u32, u32, u64)| fixed.iter().any(|f| (f.0, f.1) == (entry.0, entry.1));
        record.instructions.iter().copied().filter(known).collect()
    };
    assert_eq!(fixed_part(&restored), fixed());
    assert_eq!(fixed_part(&straight), fixed());
    assert_eq!(restored.call_targets, straight.call_targets);
    // The same instructions passed, counted or skipped, on both runs.
    let passed = |record: &Record| record.retired + number(&record.json["idle_skipped"]);
    assert_eq!(passed(&restored), passed(&straight));
    // An existing guest whose fill the store loop runs.
    same_report(
        &scratch,
        "green",
        &green_image(),
        &["--fields", "4", "--memory", FRAMEBUFFER],
        "0",
    );
}

#[cfg(feature = "rdp")]
#[test]
fn a_rendered_route_runs_the_same_with_the_record() {
    let scratch = Scratch::new("retire-route");
    let control = control_image();
    // Green inside the scan-out's border: `150 * 248 >> 8` is 145.
    let route = format!(
        "pinch64-route 1\nprogram {}\n0 wait green picture 32x24:{} region 1,1,31,23 tol 1.00 max 6\n1 0x8000 0 0\nend 12\n",
        sha256_hex(&control),
        "91".repeat(32 * 24)
    );
    let route = scratch.file("green.route", route.as_bytes());
    let options = [
        "--fields",
        "30",
        "--render",
        "--route",
        route.to_str().unwrap(),
    ];
    let record = same_report(&scratch, "route", &control, &options, FROM);
    // The route ended the run, twelve requests after the picture came.
    let requests = number(&record.json["requests"]);
    assert!((10..=16).contains(&requests), "{requests}");
    let found: Vec<_> = record
        .instructions
        .iter()
        .copied()
        .filter(|entry| (WORK..IDLE_AT).contains(&(entry.0.wrapping_sub(at(0)) / 4)))
        .collect();
    assert_eq!(found, fixed()[..found.len()]);
    assert_eq!(found.len(), (IDLE_AT - WORK) as usize);
    // The rectangle guest draws through the RDP.
    same_report(
        &scratch,
        "rectangle",
        &rectangle_image(),
        &["--fields", "4", "--render"],
        "1",
    );
}

#[test]
fn the_retire_record_refuses_what_it_cannot_honour() {
    let scratch = Scratch::new("retire-refused");
    let rom = scratch.file("green.z64", &green_image());
    let file = scratch.0.join("retire.json");
    let file_arg = file.to_str().unwrap();
    let record = ["--retire-record", file_arg];

    // Usage, before anything is read.
    let other = scratch.0.join("code.jsonl");
    let usage: [&[&str]; 3] = [
        &["--fields", "2", "--retire-from", "1"],
        &[
            "--fields",
            "2",
            "--retire-record",
            file_arg,
            "--code-stores",
            "--code-record",
            other.to_str().unwrap(),
        ],
        &[
            "--fields",
            "2",
            "--retire-record",
            file_arg,
            "--retire-from",
            "-1",
        ],
    ];
    for arguments in usage {
        let output = pinch64(
            &[
                &["cartridge", "run"][..],
                arguments,
                &[rom.to_str().unwrap()],
            ]
            .concat(),
        );
        assert_eq!(output.status.code(), Some(2), "{arguments:?}");
        assert!(output.stdout.is_empty(), "{arguments:?}");
    }

    // A first request that the run does not have.
    for from in ["2", "7"] {
        refused(
            &rom,
            &[&["--fields", "2", "--retire-from", from][..], &record].concat(),
            "input",
            "--retire-from must be less than the request count",
        );
    }
    refused(
        &rom,
        &[&["--fields", "2", "--snap-station"][..], &record].concat(),
        "input",
        "--retire-record does not survive the console reset",
    );
    // An existing file, and a file another output names.
    let existing = scratch.file("existing.json", b"earlier");
    refused(
        &rom,
        &[
            "--fields",
            "2",
            "--retire-record",
            existing.to_str().unwrap(),
        ],
        "output_paths",
        "--retire-record",
    );
    assert_eq!(std::fs::read(&existing).unwrap(), b"earlier");
    refused(
        &rom,
        &[&["--fields", "2", "--save-out", file_arg][..], &record].concat(),
        "output_paths",
        "both name",
    );
    assert!(!file.exists());

    // A state that starts after the first counted request.
    let state = scratch.0.join("at-2.state");
    let state_out = format!("2={}", state.display());
    let (output, report) = run_json(&rom, &["--fields", "3", "--state-out", &state_out]);
    assert!(output.status.success(), "{report}");
    let state_arg = state.to_str().unwrap();
    refused(
        &rom,
        &[
            &["--fields", "4", "--state", state_arg, "--retire-from", "1"][..],
            &record,
        ]
        .concat(),
        "input",
        "--retire-from: request 1 is before request 2, where --state starts this run",
    );
    assert!(!file.exists());
    // From the state's own request on, it records.
    let options = [
        &["--fields", "4", "--state", state_arg, "--retire-from", "2"][..],
        &record,
    ]
    .concat();
    let (output, report) = run_json(&rom, &options);
    assert!(output.status.success(), "{report}");
    assert_eq!(report["retire_record"]["requests"], 2);
    assert_eq!(read_record(&file).json["from_request"], 2);

    // A run that ends before the first counted request writes no file
    // and fails. This guest's RDP work halts request 0 without a renderer.
    let halting = scratch.file("rectangle.z64", &rectangle_image());
    let unwritten = scratch.0.join("unwritten.json");
    let (output, report) = run_json(
        &halting,
        &[
            "--fields",
            "3",
            "--retire-from",
            "1",
            "--retire-record",
            unwritten.to_str().unwrap(),
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{report}");
    assert_eq!(fields(&report).len(), 1, "{report}");
    assert_eq!(report["retire_record"]["written"], false, "{report}");
    assert_eq!(report["retire_record"]["requests"], 0, "{report}");
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("--retire-record: the run ended before request 1"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!unwritten.exists());
}

/// The native engine steps while the record is on, so its record and its
/// final state are the reference engine's.
#[cfg(feature = "native-cpu")]
#[test]
fn the_native_engine_writes_the_reference_engines_record() {
    let scratch = Scratch::new("retire-engines");
    let (reference_file, reference, _) = record_control(&scratch, "reference", &[]);
    let (native_file, native, _) = record_control(&scratch, "native", &["--engine", "native"]);
    assert_eq!(
        std::fs::read(native_file).unwrap(),
        std::fs::read(reference_file).unwrap()
    );
    assert_eq!(native["retire_record"], reference["retire_record"]);
    assert_eq!(native["state_digest"], reference["state_digest"]);
    assert!(native["state_digest"].is_string(), "{native}");
}

#[cfg(feature = "native-cpu")]
#[test]
fn the_retire_record_excludes_required_native_retirement() {
    let scratch = Scratch::new("retire-native");
    let rom = scratch.file("green.z64", &green_image());
    let file = scratch.0.join("retire.json");
    let output = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "2",
        "--require-native-retirement",
        "--retire-record",
        file.to_str().unwrap(),
        rom.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(2));
    assert!(!file.exists());
}

/// Run the map builder on `records` of `image`: what it printed, or
/// `None` where there is no python3 to run it with.
fn map_build(options: &[&str], image: &Path, records: &[&Path], out: &Path) -> Option<Value> {
    let tool = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/bench/map_build.py");
    assert!(tool.is_file(), "{}", tool.display());
    let output = Command::new("python3")
        .args(["-I", "-B"])
        .arg(&tool)
        .args(options)
        .arg("--out")
        .arg(out)
        .arg(image)
        .args(records)
        .output();
    let output = match output {
        Ok(output) => output,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            assert!(
                std::env::var_os("CI").is_none(),
                "python3 is needed to run tools/bench/map_build.py"
            );
            eprintln!("SKIPPED: no python3 to run tools/bench/map_build.py with");
            return None;
        }
        Err(error) => panic!("python3: {error}"),
    };
    let errors = String::from_utf8(output.stderr).unwrap();
    assert!(errors.is_empty(), "{errors}");
    assert_eq!(output.status.code(), Some(0));
    Some(serde_json::from_slice(&output.stdout).unwrap())
}

/// The functions of a map that the builder wrote: section, start, size,
/// provenance and basis, in the file's order.
fn built_functions(map: &str) -> Vec<(usize, u32, u32, String, String)> {
    let hex = |line: &str, key: &str| {
        let at = line.find(key).unwrap_or_else(|| panic!("{key}: {line}")) + key.len();
        let digits: String = line[at..]
            .chars()
            .take_while(char::is_ascii_hexdigit)
            .collect();
        u32::from_str_radix(&digits, 16).unwrap()
    };
    let quoted = |line: &str, key: &str| {
        let at = line.find(key).unwrap_or_else(|| panic!("{key}: {line}")) + key.len();
        line[at..].split('"').next().unwrap().to_owned()
    };
    let (mut section, mut functions) = (0, Vec::new());
    for line in map.lines() {
        if line == "[[section]]" {
            section += 1;
        } else if line.contains("provenance = ") {
            functions.push((
                section - 1,
                hex(line, "vram = 0x"),
                hex(line, "size = 0x"),
                quoted(line, "provenance = \""),
                quoted(line, "basis = \""),
            ));
        }
    }
    functions
}

/// The builder has only the control's record and image. Every expected
/// function below follows from the listing in [`code`].
#[test]
fn the_builder_maps_the_control_from_its_record() {
    let scratch = Scratch::new("retire-build");
    let (file, _, record) = record_control(&scratch, "control", &[]);
    let rom = scratch.0.join("control.z64");
    let built = scratch.0.join("built.toml");
    let Some(summary) = map_build(&[], &rom, &[&file], &built) else {
        return;
    };
    let text = std::fs::read_to_string(&built).unwrap();

    // The frame's code from where the record begins, which no call enters;
    // the three functions that it calls; and each overlay where it ran.
    // Sections are in the order of where they ran and then of the image.
    // An overlay here is three or four words, too few to say what lies
    // beside it, so nothing is swept there.
    let observed = |section, start: u32, words: u32| {
        (
            section,
            start,
            4 * words,
            "observed".to_owned(),
            "call".to_owned(),
        )
    };
    assert_eq!(
        built_functions(&text),
        [
            (
                0,
                at(FRAME),
                4 * (F1 - FRAME),
                "inferred".to_owned(),
                "retired".to_owned()
            ),
            observed(0, at(F1), F2 - F1),
            observed(0, at(F2), DMA - F2),
            observed(0, at(DMA), END - DMA),
            observed(1, OVERLAY, 3),
            observed(2, OVERLAY, 4),
        ],
        "{text}"
    );
    // The one word that the guest linked is a relocation with its target.
    let relocs: Vec<_> = text
        .lines()
        .filter(|line| line.contains("type = "))
        .collect();
    assert_eq!(
        relocs,
        [format!(
            "    {{ type = \"R_MIPS_26\", vram = 0x{:08X}, target_vram = 0x{:08X} }},",
            at(LINKED),
            at(F1)
        )]
    );
    assert_eq!(summary["format"], "pinch64-map-build");
    assert_eq!(summary["image"], "cartridge");
    assert_eq!(summary["image_sha256"], sha256_hex(&control_image()));
    assert_eq!(summary["retired"], record.retired);
    assert_eq!(summary["absent_from_image"]["pairs"], 0);
    assert_eq!(
        summary["functions"],
        serde_json::json!({
            "mapped": 6, "call": 5, "call_in_code": 0, "call_elsewhere": 0, "retired": 1,
            "after_function": 0,
            "bytes": 4 * (END - FRAME + 3 + 4),
            "smallest_bytes": 12, "median_bytes": 16,
        })
    );
    assert_eq!(summary["weak_placements"], 2);
    assert_eq!(summary["settled"], true);

    // The reader credits every retirement, four of them through the
    // relocation, and excludes no function.
    let files = [file.as_path(), built.as_path(), rom.as_path()];
    let (status, share) = map_share(&[], files).unwrap();
    assert_eq!(status, 0, "{share}");
    assert_eq!(share["inside"], record.retired);
    assert_eq!(share["inside_masked"], 4);
    assert_eq!(share["functions"]["mapped"], 6);
    assert_eq!(share["functions"]["reached"], 6);
    assert_eq!(share["functions"]["excluded"], 0);
    assert_eq!(summary["own_records"]["inside"], record.retired);
    // The builder reports what rests on its own relocation, as the reader does.
    assert_eq!(summary["own_records"]["inside_masked"], 4);
    assert_eq!(summary["own_records"]["share_exact"], share["share_exact"]);

    // A record of another cartridge is refused, and so is an existing map.
    let other = scratch.file("green.z64", &green_image());
    for (image, out) in [
        (&other, scratch.0.join("other.toml")),
        (&rom, built.clone()),
    ] {
        let output = Command::new("python3")
            .args(["-I", "-B"])
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/bench/map_build.py"))
            .arg("--out")
            .arg(&out)
            .arg(image)
            .arg(&file)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
    }
    assert!(!scratch.0.join("other.toml").exists());
    assert_eq!(std::fs::read_to_string(&built).unwrap(), text);
}

/// The function symbols of a big-endian ELF32 file: address to size.
fn elf_functions(elf: &[u8]) -> std::collections::BTreeMap<u32, u32> {
    let half = |at: usize| u32::from(u16::from_be_bytes(elf[at..at + 2].try_into().unwrap()));
    let word = |at: usize| u32::from_be_bytes(elf[at..at + 4].try_into().unwrap());
    assert_eq!(elf[..6], [0x7f, b'E', b'L', b'F', 1, 2]);
    let (headers, size, count) = (
        word(0x20) as usize,
        half(0x2e) as usize,
        half(0x30) as usize,
    );
    let mut functions = std::collections::BTreeMap::new();
    for header in (0..count).map(|index| headers + index * size) {
        // SHT_SYMTAB, with entries of sixteen bytes.
        if word(header + 4) != 2 {
            continue;
        }
        let (first, bytes) = (word(header + 16) as usize, word(header + 20) as usize);
        for symbol in (first..first + bytes).step_by(16) {
            // STT_FUNC in a section of the file.
            if elf[symbol + 12] & 15 == 2 && half(symbol + 14) != 0 {
                functions
                    .entry(word(symbol + 4))
                    .or_insert(word(symbol + 8));
            }
        }
    }
    functions
}

/// The pinned libdragon crash cartridge is compiled C, and its ELF names
/// its C functions. The cartridge holds that code compressed, so the map
/// is of the ELF as a derived image. The builder reads the ELF as image
/// words and interprets none of it, so its symbol table is a key to check
/// the starts against. Starts outside the key's range of addresses are
/// not compared: the vectors and the assembly entry code lie there, and
/// the ELF marks no function among them.
#[test]
fn the_builder_finds_the_functions_of_compiled_code() {
    let fixture = |name: &str| {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/libdragon-crash")
            .join(name)
    };
    let (rom, elf) = (fixture("crash.z64"), fixture("crash.elf"));
    let scratch = Scratch::new("retire-compiled");
    let file = scratch.0.join("crash.retire.json");
    let (output, report) = run_json(
        &rom,
        &["--fields", "12", "--retire-record", file.to_str().unwrap()],
    );
    assert!(output.status.success(), "{report}");

    // Against the cartridge, the builder says what it cannot place.
    let compressed = scratch.0.join("compressed.toml");
    let Some(summary) = map_build(&[], &rom, &[&file], &compressed) else {
        return;
    };
    assert_eq!(summary["image"], "cartridge");
    assert!(
        number(&summary["absent_from_image"]["pairs"]) > 3000,
        "{summary}"
    );
    assert!(number(&summary["own_records"]["inside"]) * 2 < number(&summary["retired"]));

    let built = scratch.0.join("built.toml");
    let summary = map_build(&["--derived-image"], &elf, &[&file], &built).unwrap();
    assert_eq!(summary["image"], "derived, unverified");
    let key = elf_functions(&std::fs::read(&elf).unwrap());
    let (first, last) = (
        *key.keys().next().unwrap(),
        *key.keys().next_back().unwrap(),
    );
    let text = std::fs::read_to_string(&built).unwrap();
    let reported: Vec<_> = built_functions(&text)
        .into_iter()
        .filter(|function| (first..=last).contains(&function.1))
        .collect();
    let absent: Vec<_> = reported
        .iter()
        .filter(|function| !key.contains_key(&function.1))
        .collect();
    let found = reported.len() - absent.len();
    // Gate A1's limit on starts that a key lacks is 5%. Recall is not
    // gated there. Both hold here with room: at the time of writing 1 of
    // 257 reported starts was absent, and 256 of the key's 268 were found.
    assert!(absent.len() * 20 <= reported.len(), "{absent:?}");
    assert!(found * 10 >= key.len() * 9, "{found} of {}", key.len());
    // In that range no start that a retired call gave is absent from the key.
    assert!(
        absent.iter().all(|function| function.3 == "inferred"),
        "{absent:?}"
    );
    let observed = reported.iter().filter(|f| f.3 == "observed").count();
    assert!(observed >= 100, "{observed}");

    // The record's share inside the map, on the derived image. The boot
    // code's decompressor ran from memory that the ELF does not hold: it
    // is about a tenth of this short run, so the threshold is 80.
    let files = [file.as_path(), built.as_path(), elf.as_path()];
    let (status, share) = map_share(&["--derived-image", "--threshold", "80"], files).unwrap();
    assert_eq!(status, 0, "{share}");
    assert_eq!(share["image"], "derived, unverified");
    assert_eq!(share["functions"]["excluded"], 0, "{share}");

    // Without the sweep every start comes from a call or from retired
    // code. None is then absent from the key, fewer of the key's
    // functions are found, and the record's share is the same: the
    // sweep adds only code that did not run.
    let bare = scratch.0.join("bare.toml");
    let unswept = map_build(&["--derived-image", "--no-sweep"], &elf, &[&file], &bare).unwrap();
    assert_eq!(unswept["swept"], false);
    assert_eq!(unswept["functions"]["after_function"], 0);
    assert_eq!(unswept["own_records"], summary["own_records"]);
    let starts: Vec<_> = built_functions(&std::fs::read_to_string(&bare).unwrap())
        .into_iter()
        .map(|function| function.1)
        .filter(|start| (first..=last).contains(start))
        .collect();
    // At the time of writing 185 starts, all in the key's 268.
    assert!(starts.len() >= 150, "{}", starts.len());
    assert!(starts.iter().all(|start| key.contains_key(start)));
}

/// Run `tools/bench/explore.py`: its exit status, output and errors, or
/// `None` where there is no python3 to run it with.
fn explore(arguments: &[&str]) -> Option<(i32, String, String)> {
    let tool = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/bench/explore.py");
    assert!(tool.is_file(), "{}", tool.display());
    let output = Command::new("python3")
        .args(["-I", "-B"])
        .arg(&tool)
        .arg(arguments[0])
        .args(["--binary", env!("CARGO_BIN_EXE_pinch64"), "--no-render"])
        .args(&arguments[1..])
        .output();
    let output = match output {
        Ok(output) => output,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            assert!(
                std::env::var_os("CI").is_none(),
                "python3 is needed to run tools/bench/explore.py"
            );
            eprintln!("SKIPPED: no python3 to run tools/bench/explore.py with");
            return None;
        }
        Err(error) => panic!("python3: {error}"),
    };
    Some((
        output.status.code().expect("an exit status"),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    ))
}

/// The explorer on the exact machine. The control guest does all of its
/// work by request 8 whatever the controller holds and then idles, so the
/// start segment retires everything and no later segment adds a pair.
/// Two runs with one seed agree to the byte. A plain run of the kept
/// script from boot writes the same record, and reports the digest of the
/// memory that the explorer dumped one field past its snapshot.
#[test]
fn the_explorer_replays_from_its_seed_and_from_boot() {
    let scratch = Scratch::new("retire-explore");
    let rom = scratch.file("control.z64", &control_image());
    let rom_arg = rom.to_str().unwrap();
    let run = |work: &Path, seed: &str| {
        explore(&[
            "run",
            "--work",
            work.to_str().unwrap(),
            "--seed",
            seed,
            "--rounds",
            "3",
            "--fields",
            "6",
            "--start-fields",
            "12",
            "--keep",
            "1",
            rom_arg,
        ])
    };
    let first_work = scratch.0.join("first");
    let Some((status, first, errors)) = run(&first_work, "4") else {
        return;
    };
    assert_eq!((status, errors.as_str()), (0, ""), "{first}");
    let (status, second, _) = run(&scratch.0.join("second"), "4").unwrap();
    assert_eq!(status, 0);
    assert_eq!(second, first);
    let manifest: Value = serde_json::from_str(&first).unwrap();
    assert_eq!(manifest["format"], "pinch64-explore");
    assert_eq!(manifest["image_sha256"], sha256_hex(&control_image()));
    assert_eq!(manifest["trials"], 3);
    assert_eq!(manifest["fields_run"], 12 + 3 * 6);
    let nodes = manifest["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 1, "{first}");
    assert_eq!(nodes[0]["start"], 0);
    assert_eq!(nodes[0]["end"], 11);
    // Another seed tries other inputs. This guest reads none of them.
    let (_, other, _) = run(&scratch.0.join("other"), "5").unwrap();
    let other: Value = serde_json::from_str(&other).unwrap();
    assert_eq!(other["nodes"], manifest["nodes"]);

    // The kept record is the one a plain run from boot writes, and the
    // builder maps it with every retirement inside.
    let node = first_work.join("nodes/0000");
    let script = node.join("input.script");
    let kept = std::fs::read(node.join("retire.json")).unwrap();
    assert_eq!(nodes[0]["record_sha256"], sha256_hex(&kept));
    let again = scratch.0.join("again.retire.json");
    let script_arg = script.to_str().unwrap();
    let (output, report) = run_json(
        &rom,
        &[
            "--fields",
            "12",
            "--input",
            script_arg,
            "--retire-record",
            again.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{report}");
    assert_eq!(std::fs::read(&again).unwrap(), kept);
    let built = scratch.0.join("built.toml");
    let summary = map_build(&[], &rom, &[&again], &built).unwrap();
    assert_eq!(summary["own_records"]["share"], "1/1");

    // The derived image is the cartridge and guest memory after the
    // start segment. A run from boot reports the same digest for it.
    let derived = scratch.0.join("derived.z64");
    let (status, layout, errors) = explore(&[
        "image",
        "--work",
        first_work.to_str().unwrap(),
        "--out",
        derived.to_str().unwrap(),
        rom_arg,
    ])
    .unwrap();
    assert_eq!((status, errors.as_str()), (0, ""), "{layout}");
    let layout: Value = serde_json::from_str(&layout).unwrap();
    let parts = layout["parts"].as_array().unwrap();
    assert_eq!(parts.len(), 1, "{layout}");
    assert_eq!(parts[0]["node"], 0);
    assert_eq!(parts[0]["fields"], 12);
    assert_eq!(parts[0]["offset"], control_image().len());
    assert_eq!(parts[0]["bytes"], 0x40_0000);
    let (output, report) = run_json(
        &rom,
        &[
            "--fields",
            "12",
            "--input",
            script_arg,
            "--memory",
            "0:0x400000",
        ],
    );
    assert!(output.status.success(), "{report}");
    assert_eq!(parts[0]["sha256"], report["memory"][0]["sha256"]);
    let image = std::fs::read(&derived).unwrap();
    assert_eq!(layout["sha256"], sha256_hex(&image));
    assert_eq!(image[..control_image().len()], control_image()[..]);
    // The payload ran from RDRAM, so memory holds its retired words and
    // overlay B, the last one loaded, at the overlay's address.
    let word = |physical: u32| {
        let at = control_image().len() + physical as usize;
        u32::from_be_bytes(image[at..at + 4].try_into().unwrap())
    };
    let code = code();
    assert_eq!(word(at(F1) - 0x8000_0000), code[F1 as usize]);
    assert_eq!(word(at(LINKED) - 0x8000_0000), jal(at(F1)));
    assert_eq!(word(OVERLAY - 0x8000_0000), B[0]);
    // Overlay A's three words are gone from memory, as is boot code that
    // ran in RDRAM before the payload: the layout counts both.
    assert!(number(&layout["memory_pairs_in_no_part"]) >= 3, "{layout}");
    assert!(
        number(&layout["memory_pairs_in_no_part"]) < number(&layout["memory_pairs"]) / 2,
        "{layout}"
    );
}

/// The pinned libdragon crash cartridge ends in libdragon's inspector,
/// which reads the controller, so segments differ with their input and
/// some that start from a snapshot are kept. Each kept segment is then
/// played again from boot by a plain run with its whole script: the
/// retire record and guest memory must be the explorer's, byte for byte.
#[test]
fn kept_segments_from_snapshots_replay_from_boot() {
    let rom =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/libdragon-crash/crash.z64");
    let rom_arg = rom.to_str().unwrap();
    let scratch = Scratch::new("retire-explore-replay");
    let work = scratch.0.join("work");
    let Some((status, printed, errors)) = explore(&[
        "run",
        "--work",
        work.to_str().unwrap(),
        "--seed",
        "9",
        "--rounds",
        "4",
        "--fields",
        "8",
        "--start-fields",
        "16",
        "--keep",
        "1",
        rom_arg,
    ]) else {
        return;
    };
    assert_eq!((status, errors.as_str()), (0, ""), "{printed}");
    let manifest: Value = serde_json::from_str(&printed).unwrap();
    let nodes = manifest["nodes"].as_array().unwrap();
    // A kept segment that starts from the snapshot of another kept
    // segment that itself started from one: two snapshots deep.
    let parent = |node: &Value| node["parent"].as_u64().map(|id| &nodes[id as usize]);
    assert!(
        nodes
            .iter()
            .any(|node| parent(node).and_then(parent).is_some()),
        "{printed}"
    );
    let derived = scratch.0.join("derived.z64");
    let (status, _, errors) = explore(&[
        "image",
        "--work",
        work.to_str().unwrap(),
        "--out",
        derived.to_str().unwrap(),
        "--min-gain",
        "0",
        rom_arg,
    ])
    .unwrap();
    assert_eq!((status, errors.as_str()), (0, ""));
    for node in nodes {
        let id = number(&node["id"]);
        let folder = work.join(format!("nodes/{id:04}"));
        let script = folder.join("input.script");
        assert_eq!(
            node["script_sha256"],
            sha256_hex(&std::fs::read(&script).unwrap())
        );
        let fields = (number(&node["end"]) + 1).to_string();
        let from = number(&node["start"]).to_string();
        let record = scratch.0.join(format!("boot-{id}.retire.json"));
        let (output, report) = run_json(
            &rom,
            &[
                "--fields",
                &fields,
                "--input",
                script.to_str().unwrap(),
                "--retire-from",
                &from,
                "--retire-record",
                record.to_str().unwrap(),
                "--memory",
                "0:0x400000",
            ],
        );
        assert!(output.status.success(), "node {id}: {report}");
        let kept = std::fs::read(folder.join("retire.json")).unwrap();
        assert_eq!(std::fs::read(&record).unwrap(), kept, "node {id}");
        assert_eq!(node["record_sha256"], sha256_hex(&kept), "node {id}");
        let memory = std::fs::read(folder.join("memory-400000.bin")).unwrap();
        assert_eq!(
            report["memory"][0]["sha256"],
            sha256_hex(&memory),
            "node {id}"
        );
    }
}
