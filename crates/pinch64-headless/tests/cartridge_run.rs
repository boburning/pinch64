// SPDX-License-Identifier: GPL-3.0-or-later

//! `pinch64 cartridge run` on authored cartridges booted through libdragon's
//! compatibility IPL3 (`pinch64-core/tests/fixtures`).
//!
//! Expected guest memory follows from the guest's own stores and RDP list:
//! - a CPU loop fills the 640 x 240 RGBA 5/5/5/1 framebuffer with green
//!   `0x07c1`;
//! - FILL-mode `FILL_RECTANGLE` (64, 32)-(255, 127) writes red `0xf801`. In
//!   FILL mode both rectangle edges are inclusive (N64brew "Reality Display
//!   Processor/Commands" rev. 5947); the scissor's bounds stay away from it.
//!
//! VI values are libdragon's `vi_ntsc_p` preset (`src/vi.h` at e356bf3f) with a
//! 640-pixel line, as in `pinch64-host/tests/cartridge.rs`. No expected digest
//! comes from a Pinch64 run.

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const COMPAT_IPL3: &[u8; 4096] =
    include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
/// The compatibility IPL3 copies the payload here and jumps to its start.
const SEGMENT: u32 = 0x400;
const RDP_LIST: u32 = 0xb00;
const PAYLOAD_END: u32 = 0xc00;
const FB: u32 = 0x0010_0000;
const WIDTH: u32 = 640;
const HEIGHT: u32 = 240;
const GREEN: u16 = 0x07c1;
const RED: u16 = 0xf801;
/// The red rectangle, inclusive on every edge.
const RECT_X: std::ops::RangeInclusive<u32> = 64..=255;
const RECT_Y: std::ops::RangeInclusive<u32> = 32..=127;

/// `lui`/`ori` of `value` into t1, then `sw t1, offset(t0)`.
fn store(offset: u32, value: u32) -> [u32; 3] {
    [
        0x3c09_0000 | value >> 16,
        0x3529_0000 | value & 0xffff,
        0xad09_0000 | offset,
    ]
}

fn cpu_fill_green() -> Vec<u32> {
    vec![
        0x3c09_a010, // t1 = uncached FB
        0x3c0a_a014, // t2 = FB + 640 x 240 x 2 bytes
        0x354a_b000, //    = 0xa014_b000
        0x3c0b_07c1, // t3 = two green pixels
        0x356b_07c1,
        0xad2b_0000, // loop: sw t3, 0(t1)
        0x2529_0004, // addiu t1, t1, 4
        0x152a_fffd, // bne t1, t2, loop
        0,
    ]
}

/// Submit `RDP_LIST` through DPC_START/DPC_END.
fn submit(list_words: u32) -> Vec<u32> {
    let mut code = vec![0x3c08_a410]; // lui t0, DPC
    code.extend(store(0x00, RDP_LIST));
    code.extend(store(0x04, RDP_LIST + 4 * list_words));
    code
}

const RED_RECTANGLE: [u32; 12] = [
    0x3f10_027f, // SET_COLOR_IMAGE RGBA 16-bit, width 640
    FB,
    0x2d00_0000, // SET_SCISSOR (0, 0) to (639.0, 240.0)
    0x009f_c3c0,
    0x2f30_0000, // SET_OTHER_MODES, FILL cycle
    0,
    0x3700_0000, // SET_FILL_COLOR, red in both halves
    0xf801_f801,
    0x363f_c1fc, // FILL_RECTANGLE lower right (255, 127)
    0x0010_0080, //                upper left (64, 32)
    0x2900_0000, // SYNC_FULL
    0,
];

fn video() -> Vec<u32> {
    let mut code = vec![0x3c08_a440]; // lui t0, VI
    for (offset, value) in [
        (0x04, FB),
        (0x08, WIDTH),
        (0x14, 0x03e5_2239),
        (0x18, 0x0000_020d),
        (0x1c, 0x0000_0c15),
        (0x20, 0x0c15_0c15),
        (0x24, 0x006c_02ec),
        (0x28, 0x0025_01ff),
        (0x2c, 0x000e_0204),
        (0x30, 0x400),
        (0x34, 0x400),
        // Pixel advance 3, antialiasing off (replicate), 16-bit type.
        (0x00, 0x3302),
    ] {
        code.extend(store(offset, value));
    }
    code
}

const IDLE: [u32; 2] = [0x1000_ffff, 0]; // beq zero, zero, self

/// A compatibility-IPL3 image whose payload is `code`, with `list` at `RDP_LIST`.
fn image(code: &[u32], list: &[u32]) -> Vec<u8> {
    let mut payload = code.to_vec();
    assert!(SEGMENT + 4 * payload.len() as u32 <= RDP_LIST);
    payload.resize(((RDP_LIST - SEGMENT) / 4) as usize, 0);
    payload.extend(list);
    payload.resize(((PAYLOAD_END - SEGMENT) / 4) as usize, 0);
    let mut rom = COMPAT_IPL3.to_vec();
    rom[0x10..0x14].copy_from_slice(&(4 * payload.len() as u32).to_be_bytes());
    rom.extend(payload.into_iter().flat_map(u32::to_be_bytes));
    rom
}

/// Green everywhere, drawn by the CPU, then the VI.
fn green_image() -> Vec<u8> {
    image(&[cpu_fill_green(), video(), IDLE.to_vec()].concat(), &[])
}

/// Green from the CPU, the red rectangle from the RDP, then the VI.
fn rectangle_image() -> Vec<u8> {
    let code = [
        cpu_fill_green(),
        submit(RED_RECTANGLE.len() as u32),
        video(),
        IDLE.to_vec(),
    ]
    .concat();
    image(&code, &RED_RECTANGLE)
}

/// The framebuffer the guest's stores and list declare, big-endian.
fn expected_framebuffer(rectangle: bool) -> Vec<u8> {
    (0..HEIGHT)
        .flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
        .flat_map(|(x, y)| {
            let red = rectangle && RECT_X.contains(&x) && RECT_Y.contains(&y);
            if red { RED } else { GREEN }.to_be_bytes()
        })
        .collect()
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "pinch64-cartridge-run-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn pinch64(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pinch64"))
        .args(arguments)
        .output()
        .unwrap()
}

fn run_json(image: &Path, extra: &[&str]) -> (Output, Value) {
    run_json_with(
        &mut Command::new(env!("CARGO_BIN_EXE_pinch64")),
        image,
        extra,
    )
}

fn run_json_with(command: &mut Command, image: &Path, extra: &[&str]) -> (Output, Value) {
    let output = command
        .args(["cartridge", "run", "--format", "json"])
        .args(extra)
        .arg(image)
        .output()
        .unwrap();
    let json = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "no JSON ({error}); stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        )
    });
    (output, json)
}

fn assert_restored_roundtrip(report: &mut Value, after_request: u32) {
    let roundtrip = report.as_object_mut().unwrap().remove("roundtrip").unwrap();
    assert_eq!(roundtrip["after_request"], after_request);
    assert_eq!(roundtrip["status"], "restored");
    assert!(roundtrip["bytes"].as_u64().is_some_and(|bytes| bytes > 0));
    let sha256 = roundtrip["sha256"].as_str().unwrap();
    assert_eq!(sha256.len(), 64);
    assert!(
        sha256
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    );
}

#[cfg(feature = "native-rsp")]
const RSP_SCALAR_LOOP: [u32; 8] = [
    0x2401_0000, // addiu r1, zero, 0
    0x2402_0040, // addiu r2, zero, 64
    0x2421_0003, // loop: addiu r1, r1, 3
    0x2442_ffff, // addiu r2, r2, -1
    0x1440_fffd, // bne r2, zero, loop
    0,           // nop
    0xac01_0020, // sw r1, 0x20(zero)
    0x0000_000d, // break
];

#[cfg(feature = "native-rsp")]
fn rsp_result_program(microcode: &[u32], initial_dmem: &[(u32, u32)]) -> Vec<u32> {
    let mut code = vec![0x3c08_a400]; // t0 = uncached SP memory
    for &(offset, word) in initial_dmem {
        code.extend(store(offset, word));
    }
    for (index, &word) in microcode.iter().enumerate() {
        code.extend(store(0x1000 + 4 * index as u32, word));
    }
    code.extend([
        0x3c08_a408, // t0 = SP_PC
        0xad00_0000, // start at IMEM offset 0
        0x3c08_a404, // t0 = SP registers
        0x2409_0005, // t1 = CLR_HALT | CLR_BROKE
        0xad09_0010, // release the RSP
        0x8d09_0010, // wait: lw t1, SP_STATUS(t0)
        0x3129_0001, // andi t1, t1, HALT
        0x1120_fffd, // beq t1, zero, wait
        0,
        0x3c08_a400, // t0 = uncached SP memory
        0x8d09_0020, // read the RSP's result from DMEM
        0x3c08_a000, // t0 = uncached RDRAM
        0xad09_2000, // publish the result at physical 0x2000
    ]);
    code
}

#[cfg(feature = "native-rsp")]
fn rsp_result_image(microcode: &[u32], initial_dmem: &[(u32, u32)]) -> Vec<u8> {
    let mut code = rsp_result_program(microcode, initial_dmem);
    code.extend(video());
    code.extend(IDLE);
    image(&code, &[])
}

#[cfg(feature = "native-rsp")]
fn run_rsp_result(rom: &Path, native_rsp: &str, extra: &[&str]) -> (Output, Value) {
    let mut args = vec!["--fields", "1", "--memory", "0x2000:4"];
    args.extend_from_slice(extra);
    run_json_with(
        Command::new(env!("CARGO_BIN_EXE_pinch64")).env("PINCH64_NATIVE_RSP", native_rsp),
        rom,
        &args,
    )
}

#[cfg(feature = "native-rsp")]
#[test]
fn rsp_requests_report_each_requests_compilation() {
    let scratch = Scratch::new("rsp-requests");
    let rom = scratch.file("rsp-scalar.z64", &rsp_result_image(&RSP_SCALAR_LOOP, &[]));
    for native in ["0", "1"] {
        let (output, baseline) = run_rsp_result(&rom, native, &["--rsp-block-stats"]);
        assert!(output.status.success(), "{baseline}");
        let (output, mut report) =
            run_rsp_result(&rom, native, &["--rsp-block-stats", "--rsp-requests"]);
        assert!(output.status.success(), "{report}");
        let request = report["fields"][0]
            .as_object_mut()
            .unwrap()
            .remove("rsp_blocks")
            .unwrap();
        let keys = request.as_object().unwrap().keys().collect::<Vec<_>>();
        assert_eq!(keys, ["compilation_ns", "compiled"], "{request}");
        // The only request holds the whole run's compilations.
        assert_eq!(request["compiled"], report["rsp_blocks"]["compiled"]);
        let compiled = request["compiled"].as_u64().unwrap();
        let nanos = request["compilation_ns"].as_u64().unwrap();
        if native == "1" {
            assert!(compiled > 0 && nanos > 0, "{request}");
        } else {
            assert_eq!((compiled, nanos), (0, 0));
        }
        assert_eq!(report, baseline);
    }

    // Two requests across a restore, without --rsp-block-stats: the RSP task
    // runs in the first, and the second only idles on the CPU.
    let two = |extra: &[&str]| {
        let mut args = vec![
            "--fields",
            "2",
            "--roundtrip-after",
            "1",
            "--memory",
            "0x2000:4",
        ];
        args.extend_from_slice(extra);
        run_json_with(
            Command::new(env!("CARGO_BIN_EXE_pinch64")).env("PINCH64_NATIVE_RSP", "1"),
            &rom,
            &args,
        )
    };
    let (output, baseline) = two(&[]);
    assert!(output.status.success(), "{baseline}");
    let (output, mut report) = two(&["--rsp-requests"]);
    assert!(output.status.success(), "{report}");
    assert!(report.get("rsp_blocks").is_none());
    let requests: Vec<Value> = report["fields"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .map(|field| field.as_object_mut().unwrap().remove("rsp_blocks").unwrap())
        .collect();
    assert!(
        requests[0]["compiled"].as_u64().unwrap() > 0,
        "{}",
        requests[0]
    );
    assert_eq!(
        requests[1],
        serde_json::json!({"compiled": 0, "compilation_ns": 0})
    );
    assert_eq!(report, baseline);
}

#[cfg(feature = "native-rsp")]
#[test]
fn rsp_spans_from_one_run_prepare_the_next() {
    let scratch = Scratch::new("rsp-spans");
    let rom = scratch.file("rsp-scalar.z64", &rsp_result_image(&RSP_SCALAR_LOOP, &[]));
    let spans = scratch.0.join("spans.txt");
    let (output, mut trained) = run_rsp_result(
        &rom,
        "1",
        &[
            "--rsp-block-stats",
            "--rsp-spans-out",
            spans.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{trained}");
    let out = trained
        .as_object_mut()
        .unwrap()
        .remove("rsp_spans_out")
        .unwrap();
    let text = std::fs::read_to_string(&spans).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "pinch64-rsp-spans 1");
    assert_eq!(
        out,
        serde_json::json!({"spans": lines.len() - 1, "written": true})
    );
    let demand = trained["rsp_blocks"]["compiled"].as_u64().unwrap();
    assert!(lines.len() > 1 && demand > 0);
    #[cfg(unix)]
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&spans).unwrap().permissions())
            & 0o777,
        0o600
    );

    let prepare = |file: &Path| {
        let (output, mut report) = run_rsp_result(
            &rom,
            "1",
            &["--rsp-block-stats", "--rsp-prepare", file.to_str().unwrap()],
        );
        assert!(output.status.success(), "{report}");
        let prepared = report
            .as_object_mut()
            .unwrap()
            .remove("rsp_prepare")
            .unwrap();
        (prepared, report)
    };
    // Every recorded sequence is used, and replaces one compilation.
    let (prepared, report) = prepare(&spans);
    let count = (lines.len() - 1) as u64;
    assert_eq!(prepared["status"], "prepared");
    assert_eq!(prepared["spans"], count);
    assert_eq!(prepared["compiled"], count);
    assert_eq!(prepared["refused"], 0);
    assert_eq!(prepared["used"], count);
    assert_eq!(report["rsp_blocks"]["compiled"], demand - count);
    let guest = |mut report: Value| {
        report.as_object_mut().unwrap().remove("rsp_blocks");
        report
    };
    assert_eq!(guest(report), guest(trained.clone()));

    // Every plan in this short scalar loop is ready before the first request.
    // Its preparation time belongs exclusively to the preparation report.
    let (output, report) = run_rsp_result(
        &rom,
        "1",
        &["--rsp-requests", "--rsp-prepare", spans.to_str().unwrap()],
    );
    assert!(output.status.success(), "{report}");
    assert_eq!(report["rsp_prepare"]["used"], demand);
    assert!(report["rsp_prepare"]["compilation_ns"].as_u64().unwrap() > 0);
    assert_eq!(
        report["fields"][0]["rsp_blocks"],
        serde_json::json!({"compiled": 0, "compilation_ns": 0, "prepared_used": demand})
    );
    assert!(report.get("rsp_blocks").is_none());

    // A changed word matches nothing: everything compiles on demand.
    let changed = scratch.0.join("changed.txt");
    let mut edited = lines.clone();
    let first: Vec<&str> = edited[1].split(' ').collect();
    let replaced = [&["2403ffff"][..], &first[1..]].concat().join(" ");
    edited[1] = &replaced;
    std::fs::write(&changed, edited.join("\n") + "\n").unwrap();
    let (prepared, report) = prepare(&changed);
    assert_eq!(prepared["status"], "prepared");
    assert!(prepared["used"].as_u64().unwrap() < count);
    assert_eq!(
        report["rsp_blocks"]["compiled"].as_u64().unwrap() + prepared["used"].as_u64().unwrap(),
        demand
    );
    assert_eq!(guest(report), guest(trained.clone()));

    // A malformed file prepares nothing.
    let malformed = scratch.file("malformed.txt", b"pinch64-rsp-spans 1\nnot words\n");
    let (prepared, report) = prepare(&malformed);
    assert_eq!(prepared["status"], "rejected");
    assert!(
        prepared["reason"].as_str().unwrap().contains("line 2"),
        "{prepared}"
    );
    assert_eq!(report["rsp_blocks"]["compiled"], demand);
    assert_eq!(guest(report), guest(trained));

    // A rejected second file cancels preparation for the whole request log.
    let (output, report) = run_rsp_result(
        &rom,
        "1",
        &[
            "--rsp-requests",
            "--rsp-prepare",
            spans.to_str().unwrap(),
            "--rsp-prepare",
            malformed.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{report}");
    assert_eq!(report["rsp_prepare"]["status"], "rejected");
    let request = &report["fields"][0]["rsp_blocks"];
    assert_eq!(request["compiled"], demand);
    assert!(request.get("prepared_used").is_none(), "{request}");
}

#[cfg(feature = "native-rsp")]
#[test]
fn rsp_requests_charge_prepared_plans_once_after_restore() {
    let mut code = video();
    code.extend(store(0x0c, 0x100)); // VI_V_INTR
    // The first field starts at VI_CURRENT = 36. Wait one more line to
    // start the RSP in request two, then leave request three idle.
    code.extend([
        0x240a_0026, // addiu t2, zero, 38
        0x8d09_0010, // poll: lw t1, VI_CURRENT(t0)
        0x152a_fffe, // bne t1, t2, poll
        0,
    ]);
    code.extend(rsp_result_program(&RSP_SCALAR_LOOP, &[]));
    code.extend(IDLE);
    let scratch = Scratch::new("rsp-late");
    let rom = scratch.file("late.z64", &image(&code, &[]));
    let spans = scratch.0.join("spans.txt");
    let run = |native: &str, option: &str| {
        let (output, report) = run_json_with(
            Command::new(env!("CARGO_BIN_EXE_pinch64")).env("PINCH64_NATIVE_RSP", native),
            &rom,
            &[
                "--fields",
                "3",
                "--roundtrip-after",
                "1",
                "--memory",
                "0x2000:4",
                "--rsp-requests",
                option,
                spans.to_str().unwrap(),
            ],
        );
        assert!(output.status.success(), "{report}");
        assert!(report.get("rsp_blocks").is_none());
        assert_eq!(report["fields"].as_array().unwrap().len(), 3);
        report
    };
    let mut baseline = run("1", "--rsp-spans-out");
    assert_eq!(baseline["roundtrip"]["status"], "restored");
    assert_eq!(baseline["roundtrip"]["after_request"], 1);
    assert_eq!(
        baseline["memory"][0]["sha256"],
        sha256_hex(&(64 * 3_u32).to_be_bytes())
    );
    let trained = baseline
        .as_object_mut()
        .unwrap()
        .remove("rsp_spans_out")
        .unwrap();
    assert_eq!(trained["written"], true);
    let demand = trained["spans"].as_u64().unwrap();
    assert!(demand > 0);
    for (i, count) in [0, demand, 0].into_iter().enumerate() {
        let field = baseline["fields"][i].as_object_mut().unwrap();
        assert_eq!(field.remove("rsp_blocks").unwrap()["compiled"], count);
    }
    for (native, used) in [("1", demand), ("0", 0)] {
        let mut report = run(native, "--rsp-prepare");
        let prep = report
            .as_object_mut()
            .unwrap()
            .remove("rsp_prepare")
            .unwrap();
        assert_eq!(prep["status"], "prepared");
        assert_eq!(prep["used"], used);
        for (i, taken) in [0, used, 0].into_iter().enumerate() {
            let field = report["fields"][i].as_object_mut().unwrap();
            assert_eq!(
                field.remove("rsp_blocks").unwrap(),
                serde_json::json!({"compiled": 0, "compilation_ns": 0, "prepared_used": taken})
            );
        }
        assert_eq!(report, baseline);
    }
}

#[cfg(feature = "native-rsp")]
#[test]
fn rsp_block_stats_are_opt_in_and_report_generated_execution() {
    // Keep the scalar loop running through several uncached CPU polls so it
    // has local clock windows in which to execute generated code.
    let scratch = Scratch::new("rsp-block-stats");
    let rom = scratch.file("rsp-scalar.z64", &rsp_result_image(&RSP_SCALAR_LOOP, &[]));

    let (output, baseline) = run_rsp_result(&rom, "1", &[]);
    assert!(output.status.success(), "{baseline}");
    assert!(baseline.get("rsp_blocks").is_none());
    assert_eq!(baseline["fields"][0]["outcome"], "field");
    assert_eq!(
        baseline["memory"][0]["sha256"],
        sha256_hex(&(64 * 3_u32).to_be_bytes())
    );

    let (output, mut disabled) = run_rsp_result(&rom, "0", &["--rsp-block-stats"]);
    assert!(output.status.success(), "{disabled}");
    let (output, required) = run_rsp_result(&rom, "0", &["--require-rsp-segment"]);
    assert_eq!(output.status.code(), Some(1), "{required}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--require-rsp-segment"), "{stderr}");
    assert_eq!(required, disabled);
    let stats = disabled
        .as_object_mut()
        .unwrap()
        .remove("rsp_blocks")
        .unwrap();
    assert_eq!(
        stats,
        serde_json::json!({
            "enabled": false,
            "runs": 0,
            "clocks": 0,
            "block_words": 0,
            "issue_pairs": 0,
            "compiled": 0,
            "promotions": 0,
            "product_words": 0,
            "sum_words": 0,
            "select_words": 0,
            "logic_words": 0,
            "move_words": 0,
            "transfer_words": 0,
            "segment_calls": 0,
            "interpreted_words": 0,
            "builds": 0,
            "flushes": 0,
            // Two initial words, 64 trips of four words, store and BREAK.
            "issued": {"generated": 0, "helpers": 0, "jumps": 0, "outside": 260},
        })
    );
    assert_eq!(disabled, baseline);

    let (output, mut enabled) = run_rsp_result(&rom, "1", &["--rsp-block-stats"]);
    assert!(output.status.success(), "{enabled}");
    let (output, required) = run_rsp_result(&rom, "1", &["--require-rsp-segment"]);
    assert!(output.status.success(), "{required}");
    assert_eq!(required, enabled);
    let stats = enabled
        .as_object_mut()
        .unwrap()
        .remove("rsp_blocks")
        .unwrap();
    assert_eq!(stats["enabled"], true);
    for counter in ["runs", "clocks", "compiled", "segment_calls", "builds"] {
        assert!(
            stats[counter].as_u64().is_some_and(|value| value > 0),
            "{stats}"
        );
    }
    assert_eq!(stats["interpreted_words"], 0);
    assert_eq!(stats["issue_pairs"], 0);
    assert_eq!(stats["promotions"], 0);
    assert_eq!(stats["product_words"], 0);
    assert_eq!(stats["sum_words"], 0);
    assert_eq!(stats["select_words"], 0);
    assert_eq!(stats["logic_words"], 0);
    assert_eq!(stats["move_words"], 0);
    assert_eq!(stats["transfer_words"], 0);
    assert_eq!(stats["flushes"], 0);
    let issued = &stats["issued"];
    let generated = issued["generated"].as_u64().unwrap();
    assert!(generated > 0, "{stats}");
    assert!(stats["block_words"].as_u64().unwrap() >= generated);
    assert_eq!(issued["helpers"], 0);
    assert_eq!(issued["jumps"], 0);
    assert_eq!(generated + issued["outside"].as_u64().unwrap(), 260);
    assert_eq!(enabled, baseline);
}

#[cfg(feature = "native-rsp")]
#[test]
fn rsp_issue_pairs_count_the_same_words_with_blocks_on_or_off() {
    let mut microcode = vec![0x2401_0000]; // addiu r1, zero, 0
    microcode.extend([0x2421_0001, 0x4a02_096c].repeat(16)); // addiu r1, r1, 1 + vxor v5, v1, v2
    microcode.extend([0xac01_0020, 0x0000_000d]); // sw r1, 0x20(zero) and BREAK
    let scratch = Scratch::new("rsp-pairs");
    let rom = scratch.file("pairs.z64", &rsp_result_image(&microcode, &[]));
    for mode in ["0", "1"] {
        let (output, report) = run_rsp_result(&rom, mode, &["--rsp-block-stats"]);
        assert!(output.status.success(), "{report}");
        assert_eq!(
            report["memory"][0]["sha256"],
            sha256_hex(&16_u32.to_be_bytes())
        );
        let stats = &report["rsp_blocks"];
        assert_eq!(stats["issue_pairs"], 16);
        let issued = &stats["issued"];
        let total: u64 = ["generated", "helpers", "jumps", "outside"]
            .map(|key| issued[key].as_u64().unwrap())
            .into_iter()
            .sum();
        assert_eq!(total, 35);
        assert_eq!(stats["block_words"].as_u64().unwrap() > 0, mode == "1");
    }
}

#[cfg(feature = "native-rsp")]
#[test]
fn rsp_segment_requirement_rejects_vector_only_block_runs() {
    // Repeat the transfers so the RSP reaches a local clock window. Each LDV
    // loads four bytes at element 12, and each SDV writes those bytes to 0x20.
    let mut microcode = [
        0xc802_1e03, // ldv v2[12], 0x18(zero)
        0xe802_1e04, // sdv v2[12], 0x20(zero)
    ]
    .repeat(16);
    microcode.push(0x0000_000d); // break
    let marker = 0x1234_5678_u32;
    let scratch = Scratch::new("rsp-segment-vector-only");
    let rom = scratch.file(
        "rsp-vector.z64",
        &rsp_result_image(&microcode, &[(0x18, marker)]),
    );

    let (output, report) = run_rsp_result(&rom, "1", &["--rsp-block-stats"]);
    assert!(output.status.success(), "{report}");
    assert_eq!(report["fields"][0]["outcome"], "field");
    assert_eq!(
        report["memory"][0]["sha256"],
        sha256_hex(&marker.to_be_bytes())
    );
    let stats = &report["rsp_blocks"];
    assert_eq!(stats["enabled"], true);
    for counter in ["compiled", "runs", "interpreted_words"] {
        assert!(
            stats[counter].as_u64().is_some_and(|value| value > 0),
            "{stats}"
        );
    }
    assert_eq!(stats["segment_calls"], 0);
    let issued = &stats["issued"];
    assert_eq!(issued["generated"], 0);
    assert_eq!(issued["jumps"], 0);
    let helpers = issued["helpers"].as_u64().unwrap();
    assert!(helpers > 0, "{stats}");
    assert_eq!(helpers + issued["outside"].as_u64().unwrap(), 33);

    let (output, required) = run_rsp_result(&rom, "1", &["--require-rsp-segment"]);
    assert_eq!(output.status.code(), Some(1), "{required}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--require-rsp-segment"), "{stderr}");
    assert_eq!(required, report);
}

const FRAMEBUFFER: &str = "0x100000:307200";

#[test]
fn cpu_drawn_fields_report_the_declared_framebuffer() {
    let scratch = Scratch::new("cpu");
    let rom = scratch.file("green.z64", &green_image());
    let (output, json) = run_json(&rom, &["--fields", "3", "--memory", FRAMEBUFFER]);
    assert!(output.status.success(), "{json}");
    assert_eq!(json["format"], "pinch64-cartridge-run");
    assert_eq!(json["version"], 2);
    assert_eq!(json["scanout_written"], false);
    assert_eq!(json["requested_fields"], 3);
    assert_eq!(json["renderer"], Value::Null);
    assert!(json.get("renderer_profile").is_none());
    assert_eq!(json["halt"], Value::Null);
    assert!(json.get("paks").is_none());
    assert!(json.get("input_sha256").is_none());
    assert_eq!(json["input"], serde_json::json!({"source": "default"}));
    assert_eq!(
        json["cartridge_sha256"],
        sha256_hex(&green_image()).as_str()
    );
    let fields = json["fields"].as_array().unwrap();
    assert_eq!(fields.len(), 3);
    let mut previous = 0;
    for (index, field) in fields.iter().enumerate() {
        assert_eq!(field["index"], index + 1);
        // The VI is programmed and running, so every request reaches a field.
        assert_eq!(field["outcome"], "field");
        assert_eq!(field["scanout"], Value::Null);
        let ticks = field["ticks"].as_u64().unwrap();
        assert!(ticks > previous);
        previous = ticks;
    }
    let memory = &json["memory"][0];
    assert_eq!(memory["physical"], "0x00100000");
    assert_eq!(memory["length"], 307_200);
    assert_eq!(
        memory["sha256"],
        sha256_hex(&expected_framebuffer(false)).as_str()
    );
}

/// The exact machine at cold boot has no timing overrides.
fn exact_timing() -> Value {
    let exact = serde_json::json!({"name": "exact", "version": 1, "costs": {}});
    serde_json::json!({
        "schema": 1, "requested": exact,
        "effective": [{"event": "boot", "request": 0, "ticks": 0, "profile": exact}],
    })
}

/// The fixed costs of the fast engine's current profile, in guest clocks.
fn fast_profile() -> Value {
    serde_json::json!({
        "name": "fast", "version": 8,
        "costs": {"slice_ticks": 3072, "idle_slice_ticks": 24576, "burst_instruction_ticks": 1,
                  "line_fill_ticks": 44, "rsp_half_ticks": 3},
    })
}

/// A guest that is always busy, for long enough that functions from the
/// compiling thread do most of the work. Also across a snapshot, which holds
/// nothing of the compiled code.
#[cfg(feature = "compiled-cpu")]
#[test]
fn compile_cpu_changes_nothing_but_its_report() {
    let scratch = Scratch::new("compile-cpu");
    let again = [0x1000_fff6, 0]; // beq zero, zero, the fill
    let code = [video(), cpu_fill_green(), again.to_vec()].concat();
    let rom = scratch.file("busy.z64", &image(&code, &[]));
    let run = ["--fast", "--fields", "60", "--roundtrip-after", "1"];
    let (output, interpreted) = run_json(&rom, &run);
    assert!(output.status.success(), "{interpreted}");
    assert!(interpreted.get("cpu_compilation").is_none());
    for mode in ["on", "check"] {
        let run = [&run[..], &["--compile-cpu", mode]].concat();
        let (output, mut compiled) = run_json(&rom, &run);
        assert!(output.status.success(), "{compiled}");
        let stats = compiled
            .as_object_mut()
            .unwrap()
            .remove("cpu_compilation")
            .unwrap();
        assert_eq!(stats["failure"], Value::Null);
        assert!(stats["instructions"].as_u64() > Some(100_000), "{stats}");
        assert_eq!(compiled, interpreted);
    }

    // Code readiness is a host choice. Check both other modes
    // with a restore while this program is still repeatedly drawing.
    let movie = scratch.0.join("busy.movie");
    let movie = movie.to_str().unwrap();
    let (out, recorded) = run_json(
        &rom,
        &[
            "--fast",
            "--fields",
            "20",
            "--compile-cpu",
            "on",
            "--movie-out",
            movie,
        ],
    );
    assert!(out.status.success(), "{recorded}");
    // The background worker need not have finished before this short
    // recording ends. The longer runs above check actual compiled work.
    for mode in [&[][..], &["--compile-cpu", "check"]] {
        let (out, verified) = run_json(
            &rom,
            &[
                &["--fast", "--movie", movie, "--roundtrip-after", "9"][..],
                mode,
            ]
            .concat(),
        );
        assert!(out.status.success(), "{verified}");
        assert_eq!(verified["movie"]["result"], "complete");
        assert_eq!(verified["movie"]["matched"], 20);
        assert_eq!(verified["state_digest"], recorded["state_digest"]);
    }
}

#[test]
fn a_fast_state_restored_without_fast_reports_both_profiles() {
    let scratch = Scratch::new("timing-restore");
    let rom = scratch.file("green.z64", &green_image());
    let state = scratch.0.join("after-boot.state");
    let out = format!("1={}", state.display());
    let (output, original) = run_json(&rom, &["--fields", "3", "--fast", "--state-out", &out]);
    assert!(output.status.success(), "{original}");
    let (output, resumed) = run_json(&rom, &["--fields", "3", "--state", state.to_str().unwrap()]);
    assert!(output.status.success(), "{resumed}");
    assert!(resumed.get("engine").is_none());
    let timing = &resumed["timing"];
    assert_eq!(timing["requested"], exact_timing()["requested"]);
    let changes = timing["effective"].as_array().unwrap();
    assert_eq!(changes.len(), 2);
    let saved = &original["fields"][0]["ticks"];
    assert_eq!(
        changes[0],
        serde_json::json!({
            "event": "restore", "request": 1, "ticks": saved, "profile": fast_profile()
        })
    );
    assert_eq!(changes[1]["event"], "switch");
    assert_eq!(changes[1]["request"], 1);
    assert_eq!(changes[1]["profile"], exact_timing()["requested"]);
    let switched = changes[1]["ticks"].as_u64().unwrap();
    assert!(
        (saved.as_u64().unwrap()..resumed["fields"][0]["ticks"].as_u64().unwrap())
            .contains(&switched)
    );
}

#[test]
fn the_fast_engine_draws_the_same_framebuffer_and_is_reported() {
    let scratch = Scratch::new("fast");
    let rom = scratch.file("green.z64", &green_image());
    let arguments = ["--fields", "3", "--memory", FRAMEBUFFER];
    let (_, exact) = run_json(&rom, &arguments);
    assert!(exact.get("engine").is_none());
    assert_eq!(exact["timing"], exact_timing());
    let after = ["--fast", "--roundtrip-after", "2"];
    let (output, fast) = run_json(&rom, &[&arguments[..], &after].concat());
    assert!(output.status.success(), "{fast}");
    assert_eq!(fast["engine"], "fast");
    assert_eq!(fast["timing"]["requested"], fast_profile());
    assert_eq!(fast["timing"]["effective"][1]["profile"], fast_profile());
    assert_eq!(fast["memory"], exact["memory"]);
}

/// The guest keeps copying a camera's matrix into DMEM and back out to other
/// RDRAM. The option narrows its horizontal scale from 1.5 to 1.125 on the
/// way in, still does after a restore, and leaves the guest's own matrix.
#[test]
fn a_wider_view_narrows_the_camera_that_the_rsp_loads() {
    const COPY: u32 = RDP_LIST + 0x100;
    let matrix = |across: [u32; 2]| {
        let mut words = [0; 16];
        words[0] = across[0] << 16;
        words[2] = 2; // twice as tall as wide
        words[5] = 0xffff_ffff; // depth and distance grow away from the eye
        words[7] = 0xffec_0000;
        words[8] = across[1] << 16;
        words
    };
    let own = matrix([1, 0x8000]);
    let bytes = |words: [u32; 16]| words.map(u32::to_be_bytes).concat();
    let mut code = [video(), vec![0x3c08_a404]].concat(); // lui t0, SP registers
    let start = code.len();
    for (address, length) in [(RDP_LIST, 0x08), (COPY, 0x0c)] {
        code.extend(store(0x00, 0));
        code.extend(store(0x04, address));
        code.extend(store(length, 63));
        // wait: lw t1, DMA_BUSY(t0); bne t1, zero, wait
        code.extend([0x8d09_0018, 0x1520_fffe, 0]);
    }
    let back = (start as i32 - code.len() as i32 - 1) as u16;
    code.extend([0x1000_0000 | u32::from(back), 0]); // beq zero, zero, start

    let scratch = Scratch::new("wider-view");
    let rom = scratch.file("matrix.z64", &image(&code, &own));
    let ranges = [RDP_LIST, COPY].map(|at| format!("{at:#x}:64"));
    let fields = [
        "--fields",
        "4",
        "--roundtrip-after",
        "1",
        "--memory",
        &ranges[0],
        "--memory",
        &ranges[1],
    ];
    for engine in [&[][..], &["--fast"]] {
        for (option, copied) in [(&[][..], own), (&["--wider-view"], matrix([1, 0x2000]))] {
            let (output, json) = run_json(&rom, &[&fields[..], engine, option].concat());
            assert!(output.status.success(), "{json}");
            assert_eq!(json["memory"][0]["sha256"], sha256_hex(&bytes(own)));
            assert_eq!(json["memory"][1]["sha256"], sha256_hex(&bytes(copied)));
            let reported = json.get("wider_view").and_then(Value::as_bool);
            assert_eq!(reported, (!option.is_empty()).then_some(true));
        }
    }
}

/// A movie names the timing profile it was recorded for. Its replay repeats
/// the run on that profile, and refuses any other before the guest runs.
#[test]
fn a_movie_of_the_fast_engine_replays_only_on_its_own_timing() {
    let scratch = Scratch::new("fast-movie");
    let rom = scratch.file("poll.z64", &controller_image());
    let input = scratch.file("play.script", b"0 0x1000 0 0\n2 0x8000 -2 9\n3 none\n");
    let path = |name: &str| scratch.0.join(name).to_str().unwrap().to_owned();
    let (exact, fast) = (path("exact.movie"), path("fast.movie"));
    let record = ["--fields", "4", "--input", input.to_str().unwrap()];
    let (output, json) = run_json(&rom, &[&record[..], &["--movie-out", &exact]].concat());
    assert!(output.status.success(), "{json}");
    let run = [&record[..], &["--fast", "--movie-out", &fast]].concat();
    let (output, json) = run_json(&rom, &run);
    assert!(output.status.success(), "{json}");
    assert_eq!(json["engine"], "fast");
    let recorded = &json["timing"];
    assert_eq!(recorded["effective"][1]["profile"], fast_profile());

    let exact_text = std::fs::read_to_string(&exact).unwrap();
    let text = std::fs::read_to_string(&fast).unwrap();
    assert!(!exact_text.contains("timing"));
    assert_eq!(text.lines().nth(4), Some("timing fast 8"));

    for extra in [&[][..], &["--roundtrip-after", "2"]] {
        let run = [&["--fast", "--movie", fast.as_str()], extra].concat();
        let (output, json) = run_json(&rom, &run);
        assert!(output.status.success(), "{json}");
        assert_eq!(json["movie"]["result"], "complete");
        assert_eq!(json["movie"]["matched"], 4);
        assert_eq!(json["timing"], *recorded);
    }

    // Other input still diverges at its own request.
    let changed = text.replacen("2 0x8000 -2 9", "2 0x4000 -2 9", 1);
    assert_ne!(changed, text);
    let changed = scratch.file("changed.movie", changed.as_bytes());
    let (output, json) = run_json(&rom, &["--fast", "--movie", changed.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(json["movie"]["divergence"]["request"], 2);

    let earlier = text.replacen("timing fast 8", "timing fast 7", 1);
    let earlier = scratch.file("earlier.movie", earlier.as_bytes());
    let later = text.replacen("timing fast 8", "timing fast 9", 1);
    let later = scratch.file("later.movie", later.as_bytes());
    for (movie, options, recorded, wanted) in [
        (fast.as_str(), &[][..], "fast 8", "exact 1"),
        (&exact, &["--fast"], "exact 1", "fast 8"),
        (earlier.to_str().unwrap(), &["--fast"], "fast 7", "fast 8"),
        (later.to_str().unwrap(), &["--fast"], "fast 9", "fast 8"),
        (later.to_str().unwrap(), &[], "fast 9", "exact 1"),
    ] {
        let saved = path("refused.state");
        let state_out = format!("4={saved}");
        let run = [&["cartridge", "run", "--movie", movie], options].concat();
        let run = [
            &run[..],
            &["--state-out", &state_out, rom.to_str().unwrap()],
        ]
        .concat();
        let output = pinch64(&run);
        assert_eq!(output.status.code(), Some(1));
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(
            error.contains(&format!(
                "recorded for the timing profile `{recorded}`, but this run asks for `{wanted}`"
            )),
            "{error}"
        );
        assert!(output.stdout.is_empty());
        assert!(!Path::new(&saved).exists());
    }
}

/// `--memory-out` writes the bytes that the `--memory` digest covers. The
/// guest's own fill says what they are.
#[test]
fn memory_out_writes_the_bytes_that_the_memory_digest_covers() {
    let scratch = Scratch::new("memory-out");
    let rom = scratch.file("green.z64", &green_image());
    let out = scratch.0.join("framebuffer.bin");
    let out_arg = out.to_str().unwrap();
    let options = [
        "--fields",
        "3",
        "--memory",
        FRAMEBUFFER,
        "--memory-out",
        out_arg,
    ];
    let (output, json) = run_json(&rom, &options);
    assert!(output.status.success(), "{json}");
    assert_eq!(json["memory_written"], true);
    let bytes = std::fs::read(&out).unwrap();
    assert_eq!(bytes.len(), 307_200);
    assert_eq!(json["memory"][0]["sha256"], sha256_hex(&bytes));
    let (_, plain) = run_json(&rom, &["--fields", "3", "--memory", FRAMEBUFFER]);
    assert_eq!(plain["memory"], json["memory"]);
    assert!(plain.get("memory_written").is_none());
    assert_eq!(plain["state_digest"], json["state_digest"]);
    // The bytes are the fill that the guest's listing stores.
    assert_eq!(bytes, expected_framebuffer(false));

    // An existing file is kept, and so the run does not start.
    let (output, _) = run_json(&rom, &options);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(std::fs::read(&out).unwrap(), bytes);
    // It needs exactly one range, and a range outside guest memory
    // writes no file and fails the run.
    let other = scratch.0.join("other.bin");
    let other_arg = other.to_str().unwrap();
    for arguments in [
        &["--fields", "1", "--memory-out", other_arg][..],
        &[
            "--fields",
            "1",
            "--memory",
            "0:4",
            "--memory",
            "4:4",
            "--memory-out",
            other_arg,
        ],
    ] {
        let output = pinch64(
            &[
                &["cartridge", "run"][..],
                arguments,
                &[rom.to_str().unwrap()],
            ]
            .concat(),
        );
        assert_eq!(output.status.code(), Some(2), "{arguments:?}");
    }
    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "1",
            "--memory",
            "0x10000000:4",
            "--memory-out",
            other_arg,
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{json}");
    assert_eq!(json["memory_written"], false);
    assert!(json["memory"][0]["sha256"].is_null());
    assert!(!other.exists());
}

#[test]
fn vi_memory_follows_each_field_origin_without_a_renderer() {
    const NEXT_ORIGIN: u32 = FB + 0x15;
    let mut code = vec![0x3c08_a010]; // lui t0, uncached FB
    code.extend(store(0, 0x0102_03ff));
    code.extend(store(0x14, 0xffa0_b0c0));
    code.extend(video());
    code.extend(store(0x0c, 0x100)); // VI_V_INTR
    // V_START is 37, so the first active line starts at VI_CURRENT = 36.
    // Switch origins one line later, in time for the second field.
    code.extend([
        0x240a_0026, // addiu t2, zero, 38
        0x8d09_0010, // poll: lw t1, VI_CURRENT(t0)
        0x152a_fffe, // bne t1, t2, poll
        0,
    ]);
    code.extend(store(0x04, NEXT_ORIGIN));
    code.extend(IDLE);

    let scratch = Scratch::new("vi-memory");
    let rom = scratch.file("switch-origin.z64", &image(&code, &[]));
    let (output, mut observed) = run_json(&rom, &["--fields", "2", "--vi-memory", "0x3"]);
    assert!(output.status.success(), "{observed}");
    assert_eq!(observed["renderer"], Value::Null);
    let fields = observed["fields"].as_array_mut().unwrap();
    assert_eq!(fields.len(), 2);
    // The second origin points one byte into the second word.
    for (field, (origin, bytes)) in fields
        .iter_mut()
        .zip([(FB, [1, 2, 3]), (NEXT_ORIGIN, [0xa0, 0xb0, 0xc0])])
    {
        assert_eq!(field["outcome"], "field");
        let vi_memory = field.as_object_mut().unwrap().remove("vi_memory").unwrap();
        let origin = format!("0x{origin:08X}");
        assert_eq!(
            vi_memory,
            serde_json::json!({
                "physical": origin.as_str(),
                "length": 3,
                "sha256": sha256_hex(&bytes),
                "registers": [
                    "0x00003302", origin.as_str(), "0x00000280", "0x00000100",
                    "0x00000024", "0x03E52239", "0x0000020D", "0x00000C15",
                    "0x0C150C15", "0x006C02EC", "0x002501FF", "0x000E0204",
                    "0x00000400", "0x00000400",
                ],
            })
        );
    }
    let (output, baseline) = run_json(&rom, &["--fields", "2"]);
    assert!(output.status.success(), "{baseline}");
    assert_eq!(observed, baseline);
}

#[test]
fn cpu_exceptions_report_delivery_in_each_field_request() {
    let mut code = video();
    code.extend([
        0x3c09_2000, // lui t1, CU1
        0x4089_6000, // mtc0 t1, Status: enable COP1, use the normal vector
        0x3c08_a000, // lui t0, uncached RDRAM
    ]);
    // The general exception handler clears FCSR and enters an idle loop.
    let handler = [0x44c0_f800, IDLE[0], IDLE[1]]; // ctc1 zero, FCSR; idle
    for (index, word) in handler.into_iter().enumerate() {
        code.extend(store(0x180 + 4 * index as u32, word));
    }
    code.extend([
        0x3c08_a404, // SP registers
        0x240a_0010, // SET_INTR
        0xad0a_0010, // assert SP interrupt
        0x3c09_a430, // MI registers
        0x240a_0002, // unmask SP in MI while CPU interrupts stay disabled
        0xad2a_000c,
        0x3409_0001, // ori t1, zero, 1 (round toward zero)
        0x44c9_f800, // ctc1 t1, FCSR
        0x0000_000c, // syscall at payload word 57
    ]);

    let scratch = Scratch::new("cpu-exceptions");
    let rom = scratch.file("syscall.z64", &image(&code, &[]));
    let (output, mut observed) = run_json(&rom, &["--fields", "2", "--cpu-exceptions"]);
    assert!(output.status.success(), "{observed}");
    let fields = observed["fields"].as_array_mut().unwrap();
    assert_eq!(fields.len(), 2);
    for field in fields.iter() {
        assert_eq!(field["outcome"], "field");
    }
    let first_request = fields[0]
        .as_object_mut()
        .unwrap()
        .remove("cpu_exceptions")
        .unwrap();
    assert_eq!(first_request["count"], 1);
    let first = &first_request["first"];
    let exception_ticks = first["guest_ticks"].as_u64().unwrap();
    assert!((1..fields[0]["ticks"].as_u64().unwrap()).contains(&exception_ticks));
    // The IPL3 enters at 0x8000_0400. SYSCALL is outside a delay slot, so EPC
    // is the address of the word itself (0x8000_0400 + 57 * 4).
    assert_eq!(first["epc"], "ffffffff800004e4");
    let cause = u32::try_from(first["cause"].as_u64().unwrap()).unwrap();
    assert_eq!(cause & 0x8000_047c, 0x420); // BD clear, IP2 set, ExcCode 8
    assert_eq!(first["fcsr"], 1);

    let second_request = fields[1]
        .as_object_mut()
        .unwrap()
        .remove("cpu_exceptions")
        .unwrap();
    assert_eq!(
        second_request,
        serde_json::json!({"count": 0, "first": null})
    );
    let (output, baseline) = run_json(&rom, &["--fields", "2"]);
    assert!(output.status.success(), "{baseline}");
    assert_eq!(observed, baseline);
}

#[test]
fn rdp_work_without_a_renderer_halts_and_fails() {
    let scratch = Scratch::new("halt");
    let rom = scratch.file("rect.z64", &rectangle_image());
    let (output, json) = run_json(&rom, &["--fields", "3"]);
    assert_eq!(output.status.code(), Some(1));
    // The DPC_END store is unsupported without a renderer, before any field.
    let fields = json["fields"].as_array().unwrap();
    assert_eq!(fields.len(), 1);
    assert_eq!(fields[0]["outcome"], "halted");
    assert!(fields[0].get("vi_memory").is_none());
    assert_eq!(json["halt"]["kind"], "unsupported_address");
    assert_eq!(json["halt"]["detail"], "Store at 0xFFFFFFFFA4100004");
    // The IPL3 enters the payload at KSEG0 0x8000_0400. `submit` follows the
    // nine-word fill and is seven words; its last, the DPC_END `sw`, is
    // payload word 9 + 6 = 15, at 0x8000_0400 + 15 x 4 = 0x8000_043C.
    assert_eq!(json["halt"]["pc"], "0xFFFFFFFF8000043C");
    assert_eq!(json["halt"]["ticks"], fields[0]["ticks"]);

    // A halted run still fails, but its movie ends at the halted request
    // and names the halt, so the stop can be shared and checked.
    let movie = scratch.0.join("halt.movie");
    let movie_path = movie.to_str().unwrap();
    let (output, halted) = run_json(
        &rom,
        &["--fields", "3", "--replay-trace", "--movie-out", movie_path],
    );
    assert_eq!(output.status.code(), Some(1));
    let text = std::fs::read_to_string(&movie).unwrap();
    assert_eq!(
        halted["movie_out"],
        serde_json::json!({"requests": 1, "written": true, "sha256": sha256_hex(text.as_bytes())})
    );
    assert!(
        text.contains("\nend 1\nhalt unsupported_address\ntrace\n0 "),
        "{text}"
    );
    assert_eq!(
        text.lines().last(),
        halted["fields"][0]["replay_trace"].as_str()
    );
    // The replay reproduces the halt at the same request: verified.
    let (output, replay) = run_json(&rom, &["--movie", movie_path]);
    assert!(output.status.success(), "{replay}");
    assert_eq!(replay["movie"]["result"], "complete");
    assert_eq!(replay["movie"]["matched"], 1);
    assert_eq!(replay["movie"]["halt"], "unsupported_address");
    assert_eq!(replay["halt"]["kind"], "unsupported_address");
    let text_run = pinch64(&[
        "cartridge",
        "run",
        "--movie",
        movie_path,
        rom.to_str().unwrap(),
    ]);
    assert!(text_run.status.success());
    assert!(
        String::from_utf8_lossy(&text_run.stdout)
            .contains("Movie halt unsupported_address during request 0"),
    );
    // Another recorded kind, or no `halt` line, fails the same replay.
    let other = scratch.file(
        "other.movie",
        text.replacen("halt unsupported_address", "halt address_error", 1)
            .as_bytes(),
    );
    let (output, replay) = run_json(&rom, &["--movie", other.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1), "{replay}");
    assert_eq!(replay["movie"]["result"], "diverged");
    assert_eq!(replay["movie"]["matched"], 0);
    assert_eq!(replay["movie"]["divergence"]["request"], 0);
    assert_eq!(
        replay["movie"]["divergence"]["columns"],
        serde_json::json!(["halt"])
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(
            "--movie: request 0 halted as unsupported_address, but the recording halted as address_error"
        )
    );
    let unexpected = scratch.file(
        "unexpected.movie",
        text.replacen("halt unsupported_address\n", "", 1)
            .as_bytes(),
    );
    let (output, replay) = run_json(&rom, &["--movie", unexpected.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1), "{replay}");
    assert_eq!(replay["movie"]["result"], "diverged");
    assert_eq!(replay["movie"]["matched"], 0);
    assert_eq!(replay["movie"]["divergence"]["request"], 0);
    assert_eq!(
        replay["movie"]["divergence"]["columns"],
        serde_json::json!(["halt"])
    );
    assert_eq!(replay["halt"]["kind"], "unsupported_address");
    // A recorded halt that the replay does not reach fails too.
    let idle = scratch.file("idle.z64", &image(&[video(), IDLE.to_vec()].concat(), &[]));
    let idle_movie = scratch.0.join("idle.movie");
    let (output, recorded) = run_json(
        &idle,
        &["--fields", "1", "--movie-out", idle_movie.to_str().unwrap()],
    );
    assert!(output.status.success(), "{recorded}");
    let idle_text = std::fs::read_to_string(&idle_movie).unwrap();
    let claimed = scratch.file(
        "claimed.movie",
        idle_text
            .replacen("\ntrace\n", "\nhalt unsupported_address\ntrace\n", 1)
            .as_bytes(),
    );
    let (output, replay) = run_json(&idle, &["--movie", claimed.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1), "{replay}");
    assert_eq!(replay["movie"]["result"], "diverged");
    assert_eq!(replay["movie"]["matched"], 0);
    assert_eq!(replay["movie"]["divergence"]["request"], 0);
    assert_eq!(
        replay["movie"]["divergence"]["columns"],
        serde_json::json!(["halt"])
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(
            "--movie: the recording halted during request 0 as unsupported_address, but this run did not halt"
        )
    );
    // A Pak change planned after the halt was never made: no movie.
    let unmade = scratch.0.join("unmade.movie");
    let (output, refused) = run_json(
        &rom,
        &[
            "--fields",
            "3",
            "--pak-change",
            "1:1=rumble",
            "--movie-out",
            unmade.to_str().unwrap(),
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(refused["movie_out"]["written"], false);
    assert!(!unmade.exists());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("--pak-change 1:1=rumble was not made by the end")
    );

    let (output, mut observed) = run_json(
        &rom,
        &[
            "--fields",
            "3",
            "--vi-memory",
            "4",
            "--replay-trace",
            "--input-digest",
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("no VI field started"));
    let input = observed
        .as_object_mut()
        .unwrap()
        .remove("input_sha256")
        .unwrap();
    // Only the halted request used input: controller 1 was neutral, 2–4 empty.
    let mut ports = [0; 20];
    ports[0] = 1;
    assert_eq!(input, sha256_hex(&ports).as_str());
    let trace = observed["fields"][0]
        .as_object_mut()
        .unwrap()
        .remove("replay_trace")
        .unwrap();
    assert_eq!(
        trace,
        format!("0 {} - -", json["state_digest"].as_str().unwrap())
    );
    assert_eq!(observed, json);
}

#[test]
fn a_blank_vi_reports_no_field_in_text() {
    // The guest never programs the VI, so each request ends at its budget.
    let scratch = Scratch::new("blank");
    let rom = scratch.file("idle.z64", &image(&IDLE, &[]));
    let output = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "2",
        "--memory",
        "0x400:8",
        rom.to_str().unwrap(),
    ]);
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[0],
        format!("Cartridge SHA-256 {}", sha256_hex(&image(&IDLE, &[])))
    );
    assert_eq!(lines[1], "Renderer none");
    assert!(lines[2].starts_with("Field 1 no_field ticks "), "{text}");
    assert!(lines[3].starts_with("Field 2 no_field ticks "), "{text}");
    // The IPL3 copied the payload, the idle loop, to physical 0x400.
    let idle: Vec<u8> = IDLE.iter().flat_map(|word| word.to_be_bytes()).collect();
    // No AI DMA ran, so the whole-run digest covers zero bytes.
    assert_eq!(lines[4], format!("Audio 0 frames {}", sha256_hex(&[])));
    assert_eq!(
        lines[5],
        format!("Memory 0x00000400+0x8 {}", sha256_hex(&idle))
    );
    assert!(lines[6].starts_with("State digest "));
    assert_eq!(lines[7], "Requested timing exact v1");
    assert_eq!(lines[8], "Guest timing boot at request 0 tick 0: exact v1");
    assert!(!lines.iter().any(|line| line.starts_with("Input SHA-256 ")));

    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "1",
            "--vi-memory",
            "4",
            "--replay-trace",
            "--input-digest",
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(json["fields"][0]["outcome"], "no_field");
    assert!(json["fields"][0].get("vi_memory").is_none());
    let mut ports = [0; 20];
    ports[0] = 1;
    assert_eq!(json["input_sha256"], sha256_hex(&ports).as_str());
    assert_eq!(
        json["fields"][0]["replay_trace"],
        format!("0 {} - -", json["state_digest"].as_str().unwrap())
    );
}

#[test]
fn input_digest_covers_scripted_requests_in_order_until_an_early_stop() {
    let scratch = Scratch::new("input-digest");
    // This guest programs the VI and never polls the controllers.
    let code = [video(), IDLE.to_vec()].concat();
    let rom = scratch.file("vi.z64", &image(&code, &[]));
    // The comment is in the file's hash but delivers nothing.
    let script = b"# raw bytes\n0 none\n0 port 2 0x1234 -2 9\n0 port 4 0x0000 0 0\n\
          1 0x0000 0 0\n1 port 2 none\n1 port 3 0xabcd 127 -128\nend 2\n";
    let input = scratch.file("input.script", script);
    let args = [
        "--fields",
        "2",
        "--input",
        input.to_str().unwrap(),
        "--input-digest",
    ];
    let first = [
        0, 0, 0, 0, 0, // port 1 is empty
        1, 0x12, 0x34, 0xfe, 9, // port 2 is active
        0, 0, 0, 0, 0, // port 3 is empty
        1, 0, 0, 0, 0, // port 4 is neutral
    ];
    let second = [
        1, 0, 0, 0, 0, // port 1 is neutral
        0, 0, 0, 0, 0, // port 2 disconnected
        1, 0xab, 0xcd, 127, 0x80, // port 3 is active
        1, 0, 0, 0, 0, // port 4 stays neutral
    ];
    let (output, full) = run_json(&rom, &args);
    assert!(output.status.success(), "{full}");
    let fields = full["fields"].as_array().unwrap();
    assert_eq!(fields.len(), 2);
    assert!(fields.iter().all(|field| field["outcome"] == "field"));
    let expected = sha256_hex(&[first, second].concat());
    assert_eq!(full["input_sha256"], expected.as_str());
    // The source names the script file itself, apart from the states delivered.
    assert_eq!(
        full["input"],
        serde_json::json!({
            "source": "script",
            "script_sha256": sha256_hex(script),
        })
    );

    // The IPL3 copies the VI setup's first instruction to 0x400 before
    // the first request ends.
    let (output, early) = run_json(
        &rom,
        &[args.as_slice(), &["--until-memory", "0x400:3c08a440"]].concat(),
    );
    assert!(output.status.success(), "{early}");
    assert_eq!(early["requested_fields"], 2);
    assert_eq!(early["fields"].as_array().unwrap().len(), 1);
    assert_eq!(early["fields"][0]["outcome"], "field");
    assert_eq!(early["input_sha256"], sha256_hex(&first).as_str());

    let output = pinch64(
        &[
            ["cartridge", "run"].as_slice(),
            args.as_slice(),
            &[rom.to_str().unwrap()],
        ]
        .concat(),
    );
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    let expected_line = format!("Input SHA-256 {expected}");
    assert!(text.lines().any(|line| line == expected_line), "{text}");
}

/// 64 stereo frames: left counts up from 0, right is its negation scaled.
/// The payload places them at `RDP_LIST`, which AI then reads.
fn pcm_frames() -> Vec<u32> {
    (0..64i16)
        .map(|n| (u32::from((n * 256) as u16) << 16) | u32::from((-n * 3) as u16))
        .collect()
}

/// AI_DACRATE value: the slowest rate, 16,384 VI clocks per sample (about
/// 2.97 kHz on NTSC), so the 64 frames (about 21.5 ms) span field requests.
const DACRATE: u32 = 0x3fff;

/// Program AI to play the 256-byte buffer at `RDP_LIST` once, then the VI.
fn audio_image() -> Vec<u8> {
    let mut code = vec![0x3c08_a450]; // lui t0, AI
    for (offset, value) in [
        (0x10, DACRATE),
        (0x14, 15), // AI_BITRATE
        (0x08, 1),  // AI_CONTROL: DMA enable
        (0x00, RDP_LIST),
        (0x04, 4 * pcm_frames().len() as u32), // AI_LEN starts the buffer
    ] {
        code.extend(store(offset, value));
    }
    image(&[code, video(), IDLE.to_vec()].concat(), &pcm_frames())
}

#[test]
fn guest_audio_is_reported_per_field_and_for_the_run() {
    let scratch = Scratch::new("audio");
    let rom = scratch.file("audio.z64", &audio_image());
    let (output, json) = run_json(&rom, &["--fields", "3"]);
    assert!(output.status.success(), "{json}");
    // The guest stored these words big-endian, the order AI reads them.
    let expected: Vec<u8> = pcm_frames().iter().flat_map(|w| w.to_be_bytes()).collect();
    let mut delivered = 0;
    let mut fields_with_audio = 0;
    for field in json["fields"].as_array().unwrap() {
        let audio = &field["audio"];
        if audio.is_null() {
            continue;
        }
        let frames = audio["frames"].as_u64().unwrap() as usize;
        // NTSC VI clock (N64brew "Audio Interface"); DACRATE + 1 per sample.
        assert_eq!(audio["clock_hz"], 48_681_818);
        assert_eq!(audio["clocks_per_sample"], DACRATE + 1);
        assert_eq!(audio["incomplete"], false);
        assert_eq!(
            audio["pcm_sha256"],
            sha256_hex(&expected[4 * delivered..4 * (delivered + frames)]).as_str()
        );
        delivered += frames;
        fields_with_audio += 1;
    }
    assert_eq!(delivered, 64, "{json}");
    assert!(fields_with_audio >= 2, "{json}");
    assert_eq!(json["audio"]["frames"], 64);
    assert_eq!(json["audio"]["incomplete"], false);
    assert_eq!(json["audio"]["pcm_sha256"], sha256_hex(&expected).as_str());

    // The text form reports the same run digest.
    let text = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "3",
        "--replay-trace",
        rom.to_str().unwrap(),
    ]);
    assert!(text.status.success());
    let text = String::from_utf8(text.stdout).unwrap();
    assert!(!text.contains(" ai_activity "), "{text}");
    assert!(
        text.contains(&format!("\nAudio 64 frames {}\n", sha256_hex(&expected))),
        "{text}"
    );
    // The desktop hashes little-endian i16 samples, in the same channel order.
    let mut traces = text.lines().filter_map(|line| line.strip_prefix("Trace "));
    let mut offset = 0;
    // Field lines carry the same per-request digests as the JSON.
    for (index, field) in json["fields"].as_array().unwrap().iter().enumerate() {
        assert!(field.get("replay_trace").is_none());
        let trace = traces.next().unwrap();
        let tokens: Vec<_> = trace.split_whitespace().collect();
        assert_eq!(tokens.len(), 4);
        assert_eq!(tokens[0], index.to_string());
        assert_eq!(tokens[2], "-");
        let count = field["audio"]["frames"].as_u64().unwrap_or_default() as usize;
        if count == 0 {
            assert_eq!(tokens[3], "-");
        } else {
            let end = offset + count * 4;
            let samples: Vec<_> = expected[offset..end]
                .as_chunks::<2>()
                .0
                .iter()
                .flat_map(|pair| [pair[1], pair[0]])
                .collect();
            assert_eq!(tokens[3], format!("{count}:{}", sha256_hex(&samples)));
            offset = end;
        }
        let audio = &field["audio"];
        if !audio.is_null() {
            let suffix = format!(
                " audio {} frames 48681818/{} {}",
                audio["frames"],
                DACRATE + 1,
                audio["pcm_sha256"].as_str().unwrap()
            );
            let line = text
                .lines()
                .find(|line| line.starts_with(&format!("Field {} ", index + 1)))
                .unwrap();
            assert!(line.ends_with(&suffix), "{line}");
        }
    }
}

/// Play the buffer at DACRATE 1522, wait for AI_LEN 0, then play it again at
/// DACRATE 2207: a rate change while no transfer is active, well inside the
/// first field request (each pass takes about 2 or 3 ms).
fn two_rate_image() -> Vec<u8> {
    let mut code = vec![0x3c08_a450]; // lui t0, AI
    for dacrate in [1522, 2207] {
        for (offset, value) in [
            (0x10, dacrate),
            (0x14, 15), // AI_BITRATE
            (0x08, 1),  // AI_CONTROL: DMA enable
            (0x00, RDP_LIST),
            (0x04, 4 * pcm_frames().len() as u32),
        ] {
            code.extend(store(offset, value));
        }
        code.extend([
            0x8d0c_0004, // lw t4, AI_LEN: the bytes left in the buffer
            0x1580_fffe, // bnez t4, back one
            0,
        ]);
    }
    image(&[code, video(), IDLE.to_vec()].concat(), &pcm_frames())
}

#[test]
fn a_rate_change_within_a_request_keeps_both_rates_audio() {
    let scratch = Scratch::new("two-rates");
    let rom = scratch.file("rates.z64", &two_rate_image());
    let (output, json) = run_json(&rom, &["--fields", "2", "--replay-trace"]);
    assert!(output.status.success(), "{json}");
    let once: Vec<u8> = pcm_frames().iter().flat_map(|w| w.to_be_bytes()).collect();
    let twice = [once.clone(), once].concat();
    assert_eq!(json["audio"]["frames"], 128, "{json}");
    assert_eq!(json["audio"]["incomplete"], false);
    assert_eq!(json["audio"]["pcm_sha256"], sha256_hex(&twice).as_str());
    // The rate changes inside one request: that field reports both segments.
    let field = json["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|field| {
            field["audio"]["segments"]
                .as_array()
                .is_some_and(|s| s.len() == 2)
        })
        .unwrap_or_else(|| panic!("no field with two segments: {json}"));
    let segments = field["audio"]["segments"].as_array().unwrap();
    assert_eq!(segments[0]["clocks_per_sample"], 1523);
    assert_eq!(segments[1]["clocks_per_sample"], 2208);
    assert_eq!(segments[1]["frames"], 64);
    assert_eq!(field["audio"]["clocks_per_sample"], 2208);

    let (output, mut observed) =
        run_json(&rom, &["--fields", "2", "--replay-trace", "--ai-activity"]);
    assert!(output.status.success(), "{observed}");
    let expected: Vec<_> = observed["fields"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .map(|request| {
            // Both unchanged buffers play in one request. Each starts with one
            // silent frame followed by 63 nonzero frames. The other request
            // has no submissions or playback.
            // The compatibility boot writes zeros through SP DMA before
            // the payload arrives. Only the first submission pairs with it.
            let plays = u64::from(request["index"] == field["index"]);
            let expected = serde_json::json!({
                "sp_silent_to_silent": plays,
                "sp_silent_to_nonzero": 63 * plays,
                "sp_nonzero_to_silent": 0,
                "sp_nonzero_to_nonzero": 0,
                "submitted_buffers": 2 * plays,
                "submitted_frames": 128 * plays,
                "silent_to_nonzero": 0,
                "nonzero_to_silent": 0,
                "silent_to_silent": 2 * plays,
                "nonzero_to_nonzero": 126 * plays,
                "unpaired_silent": 0,
                "unpaired_nonzero": 0,
            });
            let activity = request
                .as_object_mut()
                .unwrap()
                .remove("ai_activity")
                .unwrap();
            assert_eq!(activity, expected);
            expected
        })
        .collect();
    assert_eq!(observed, json);

    let text = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "2",
        "--ai-activity",
        rom.to_str().unwrap(),
    ]);
    assert!(text.status.success());
    let text = String::from_utf8(text.stdout).unwrap();
    let reports: Vec<Value> = text
        .lines()
        .filter_map(|line| line.split_once(" ai_activity "))
        .map(|(_, activity)| serde_json::from_str(activity).unwrap())
        .collect();
    assert_eq!(reports, expected, "{text}");
}

#[test]
fn startup_failures_report_the_stage_before_any_field_request() {
    let scratch = Scratch::new("startup");
    let rom = scratch.file("counter.z64", &sram_counter_image());
    let missing = scratch.0.join("missing");
    let truncated = scratch.file("truncated.z64", &[0x80, 0x37, 0x12, 0x40]);
    let bad_input = scratch.file("bad.script", b"0 nonsense\n");
    let save_out = scratch.file("export.sav", b"keep this export");
    let scanout = scratch.0.join("absent.ppm");
    let save_out_arg = save_out.to_str().unwrap();
    let missing_arg = missing.to_str().unwrap();
    let bad_input_arg = bad_input.to_str().unwrap();

    let cases: &[(&str, &str, &Path, &[&str], &str)] = &[
        (
            "output_paths",
            "error",
            &rom,
            &["--save", save_out_arg],
            "--save and --save-out both name",
        ),
        (
            "read_image",
            "error",
            &missing,
            &[],
            "cannot read cartridge image",
        ),
        (
            "read_save",
            "error",
            &rom,
            &["--save", missing_arg],
            "cannot read save file",
        ),
        (
            "boot",
            "error",
            &truncated,
            &[],
            "incomplete cartridge header or IPL3",
        ),
        (
            "input",
            "error",
            &rom,
            &["--input", bad_input_arg],
            "expected `FIELD 0xBUTTONS X Y`",
        ),
        #[cfg(not(feature = "rdp"))]
        ("renderer", "unsupported", &rom, &[], "--features rdp"),
    ];
    for &(stage, outcome, image, extra, diagnostic) in cases {
        let mut args = vec![
            "--fields",
            "1",
            "--save-out",
            save_out_arg,
            "--render",
            "--scanout",
            scanout.to_str().unwrap(),
        ];
        args.extend_from_slice(extra);
        let (output, json) = run_json(image, &args);
        assert_eq!(output.status.code(), Some(1), "{stage}");
        assert_eq!(
            json,
            serde_json::json!({
                "format": "pinch64-cartridge-startup",
                "version": 1,
                "outcome": outcome,
                "stage": stage,
                "requests_attempted": 0,
            }),
            "{stage}"
        );
        let mut text_args = vec!["cartridge", "run"];
        text_args.extend(args);
        text_args.push(image.to_str().unwrap());
        let text = pinch64(&text_args);
        assert_eq!(text.status.code(), Some(1), "{stage}");
        assert!(text.stdout.is_empty(), "{stage}");
        assert_eq!(output.stderr, text.stderr, "{stage}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(diagnostic), "{stage}: {stderr}");
        if stage != "renderer" {
            assert!(
                stderr.contains(scratch.0.to_str().unwrap()),
                "{stage}: {stderr}"
            );
        }
        assert_eq!(
            std::fs::read(&save_out).unwrap(),
            b"keep this export",
            "{stage}"
        );
        assert!(!scanout.exists(), "{stage}");
    }
}

#[test]
fn bad_arguments_are_rejected() {
    let scratch = Scratch::new("args");
    let rom = scratch.file("green.z64", &green_image());
    let rom = rom.to_str().unwrap();
    for range in [
        "0x100000",
        "0x100000:0",
        "0xffffffff:2",
        "x:4",
        "+16:4",
        "0x+10:4",
        "0x100000000:4",
    ] {
        let output = pinch64(&["cartridge", "run", "--fields", "1", "--memory", range, rom]);
        assert_eq!(output.status.code(), Some(2), "{range}");
    }
    for length in ["0", "0x0", "no", "0x+10", "0x100000000"] {
        let output = pinch64(&[
            "cartridge",
            "run",
            "--fields",
            "1",
            "--vi-memory",
            length,
            rom,
        ]);
        assert_eq!(output.status.code(), Some(2), "{length}");
    }
    let output = pinch64(&["cartridge", "run", "--fields", "0", rom]);
    assert_eq!(output.status.code(), Some(2));
    let json = pinch64(&["cartridge", "run", "--format", "json", "--fields", "0", rom]);
    assert_eq!(json.status.code(), Some(2));
    assert!(json.stdout.is_empty());
    assert_eq!(json.stderr, output.stderr);
    let output = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "1",
        "--scanout",
        "x.ppm",
        rom,
    ]);
    assert_eq!(output.status.code(), Some(2));
    let output = pinch64(&["cartridge", "run", "--fields", "1", "--rdp-draws", rom]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--render"));
    // Gamma dither needs a renderer. Movies cannot describe these
    // picture choices, so both recording and playback exclude them.
    let movie = scratch.0.join("new.movie");
    let movie = movie.to_str().unwrap();
    for (arguments, usage) in [
        (&["--no-vi-gamma-dither"][..], "--render"),
        (
            &["--wider-view", "--movie-out", movie],
            "cannot be used with",
        ),
        (&["--wider-view", "--movie", movie], "cannot be used with"),
        (
            &["--wider-view", "--flat-shape", "--movie-out", movie],
            "cannot be used with",
        ),
        (
            &["--wider-view", "--flat-shape", "--movie", movie],
            "cannot be used with",
        ),
        (
            &["--render", "--no-vi-gamma-dither", "--movie-out", movie],
            "cannot be used with",
        ),
        (
            &["--render", "--no-vi-gamma-dither", "--movie", movie],
            "cannot be used with",
        ),
    ] {
        let output = pinch64(&[&["cartridge", "run", "--fields", "1"], arguments, &[rom]].concat());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{arguments:?}: {stderr}");
        assert!(stderr.contains(usage), "{arguments:?}: {stderr}");
        assert!(output.stdout.is_empty(), "{arguments:?}");
    }
    // A range beyond RDRAM is not guest memory the session can observe: the
    // report still lists it, and the command fails.
    let (output, json) = run_json(
        Path::new(rom),
        &[
            "--fields",
            "1",
            "--memory",
            "0x3f00000:4",
            "--memory",
            "0:4",
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(json["memory"][0]["sha256"], Value::Null);
    assert!(json["memory"][1]["sha256"].is_string());
    assert!(String::from_utf8_lossy(&output.stderr).contains("not observable"));
    // A range may end exactly at the top of the 32-bit physical space.
    let (output, json) = run_json(
        Path::new(rom),
        &["--fields", "1", "--memory", "0xffffffff:1"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(json["memory"][0]["sha256"], Value::Null);
    // Reading 8 MiB from a nonzero origin crosses the end of RDRAM.
    let (output, json) = run_json(Path::new(rom), &["--fields", "1", "--vi-memory", "8388608"]);
    assert_eq!(output.status.code(), Some(1));
    let field = &json["fields"][0];
    assert_eq!(field["outcome"], "field");
    assert_eq!(field["vi_memory"]["physical"], "0x00100000");
    assert_eq!(field["vi_memory"]["length"], 8_388_608);
    assert_eq!(field["vi_memory"]["sha256"], Value::Null);
    assert!(String::from_utf8_lossy(&output.stderr).contains("not observable"));
    #[cfg(not(feature = "rdp"))]
    {
        let output = pinch64(&["cartridge", "run", "--fields", "1", "--render", rom]);
        assert_eq!(output.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&output.stderr).contains("--features rdp"));
    }
}

#[cfg(feature = "rdp")]
#[path = "cartridge_run/scene.rs"]
mod scene;

#[cfg(feature = "rdp")]
#[path = "cartridge_run/homebrew_scene.rs"]
mod homebrew_scene;

#[path = "cartridge_run/homebrew_crash.rs"]
mod homebrew_crash;

#[path = "cartridge_run/homebrew_overlay.rs"]
mod homebrew_overlay;

#[cfg(feature = "rdp")]
#[path = "cartridge_run/homebrew_training.rs"]
mod homebrew_training;

#[path = "cartridge_run/homebrew_gdb.rs"]
mod homebrew_gdb;

#[path = "cartridge_run/homebrew_usb.rs"]
mod homebrew_usb;

#[path = "cartridge_run/console.rs"]
mod console;

#[path = "cartridge_run/rollback.rs"]
mod rollback;

#[path = "cartridge_run/state.rs"]
mod state;

#[path = "cartridge_run/script_timing.rs"]
mod script_timing;

#[path = "cartridge_run/route.rs"]
mod route;

#[path = "cartridge_run/retire.rs"]
mod retire;

#[cfg(feature = "room")]
#[path = "cartridge_run/room.rs"]
mod room;

#[cfg(feature = "rdp")]
#[path = "cartridge_run/coverage_restore.rs"]
mod coverage_restore;

#[cfg(feature = "rdp")]
mod rendered {
    use super::*;

    /// Parse a binary PPM written by `--scanout`.
    pub(super) fn ppm(bytes: &[u8]) -> (u32, u32, &[u8]) {
        let header_end = bytes
            .iter()
            .enumerate()
            .filter(|&(_, &b)| b == b'\n')
            .nth(2)
            .unwrap()
            .0
            + 1;
        let header = std::str::from_utf8(&bytes[..header_end]).unwrap();
        let mut parts = header.split_whitespace();
        assert_eq!(parts.next(), Some("P6"));
        let width = parts.next().unwrap().parse().unwrap();
        let height = parts.next().unwrap().parse().unwrap();
        assert_eq!(parts.next(), Some("255"));
        (width, height, &bytes[header_end..])
    }

    /// `--render` without a usable Vulkan device fails at the renderer stage
    /// before any field request. Linux only: elsewhere Granite can open a
    /// driver directly (MoltenVK on macOS), which ignores the loader variables.
    #[cfg(target_os = "linux")]
    #[test]
    fn render_without_a_vulkan_device_fails_without_fields() {
        let scratch = Scratch::new("render-no-vulkan");
        let rom = scratch.file("rect.z64", &rectangle_image());
        // With these set, the loader searches no other driver manifests.
        let missing = scratch.0.join("missing-icd.json");
        let scanout = scratch.0.join("scanout.ppm");
        let (output, json) = run_json_with(
            Command::new(env!("CARGO_BIN_EXE_pinch64"))
                .env_remove("GRANITE_VULKAN_LIBRARY")
                .env_remove("VK_ADD_DRIVER_FILES")
                .env("VK_ICD_FILENAMES", &missing)
                .env("VK_DRIVER_FILES", &missing),
            &rom,
            &[
                "--render",
                "--fields",
                "3",
                "--scanout",
                scanout.to_str().unwrap(),
            ],
        );
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(
            json,
            serde_json::json!({
                "format": "pinch64-cartridge-startup",
                "version": 1,
                "outcome": "error",
                "stage": "renderer",
                "requests_attempted": 0,
            })
        );
        assert!(!scanout.exists());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("--render: no usable Vulkan device"),
            "{stderr}"
        );
    }

    #[test]
    fn rdp_draws_report_one_authored_fill_in_its_field_request() {
        let mut list = RED_RECTANGLE;
        list[0] = 0x3f10_013f; // SET_COLOR_IMAGE RGBA 16-bit, width 320
        list[3] = 0x004f_c3c0; // SET_SCISSOR right edge 319.0, bottom 240.0
        // Submit the list once before starting the VI, which scans out at width 640.
        let code = [
            cpu_fill_green(),
            submit(list.len() as u32),
            video(),
            IDLE.to_vec(),
        ]
        .concat();
        let scratch = Scratch::new("rdp-draws");
        let rom = scratch.file("draw-once.z64", &image(&code, &list));
        let args = ["--fields", "3", "--render", "--vi-memory", "307200"];
        let (output, baseline) = run_json(&rom, &args);
        assert!(output.status.success(), "{baseline}");
        let (output, mut observed) = run_json(&rom, &[args.as_slice(), &["--rdp-draws"]].concat());
        assert!(output.status.success(), "{observed}");

        let fields = observed["fields"].as_array_mut().unwrap();
        assert_eq!(fields.len(), 3);
        for (index, field) in fields.iter_mut().enumerate() {
            assert_eq!(field["outcome"], "field");
            assert_eq!(field["scanout"]["capture_stage"], "renderer_scanout");
            assert_eq!(field["scanout"]["width"], WIDTH);
            let draws = field.as_object_mut().unwrap().remove("rdp_draws").unwrap();
            let targets = if index == 0 {
                serde_json::json!([{
                    "physical": "0x00100000",
                    "width": 320,
                    "bytes_per_pixel": 2,
                    "triangles": 0,
                    "texture_rectangles": 0,
                    "fill_rectangles": 1,
                }])
            } else {
                serde_json::json!([])
            };
            let publications = u64::from(index == 0);
            assert_eq!(
                draws,
                serde_json::json!({
                    "targets": targets,
                    "unassigned": 0,
                    "omitted": 0,
                    "publications": publications,
                }),
                "field {}",
                index + 1
            );
        }
        assert_eq!(observed, baseline);
    }

    #[test]
    fn rendered_fields_report_memory_and_scanout_digests() {
        let scratch = Scratch::new("render");
        let rom = scratch.file("rect.z64", &rectangle_image());
        // Replacing a capture must not alter an archived hard link.
        let picture = scratch.file("field.ppm", b"P6\n1 1\n255\nabc");
        let archived = scratch.0.join("archived.ppm");
        std::fs::hard_link(&picture, &archived).unwrap();
        let picture_arg = picture.to_str().unwrap().to_owned();
        let (output, json) = run_json(
            &rom,
            &[
                "--fields",
                "3",
                "--render",
                "--rdp-draws",
                "--memory",
                FRAMEBUFFER,
                "--vi-memory",
                "307200",
                "--scanout",
                &picture_arg,
            ],
        );
        assert!(output.status.success(), "{json}");
        eprintln!("renderer: {}", json["renderer"]);
        assert!(json["renderer"].is_string());
        let profile = &json["renderer_profile"];
        assert_eq!(profile["minimum"]["layout_storage_buffers"], 14);
        assert_eq!(profile["enabled"]["storage_buffer_8bit"], true);
        assert_eq!(profile["enabled"]["storage_buffer_16bit"], true);
        assert_eq!(profile["render_scale"], 1);
        assert_eq!(profile["shader_bank_sha256"].as_str().unwrap().len(), 64);
        assert_eq!(json["halt"], Value::Null);
        assert!(std::fs::read(archived).unwrap() == b"P6\n1 1\n255\nabc");
        assert_eq!(json["scanout_written"], true);
        // The renderer's RDRAM effects are guest memory.
        let expected_digest = sha256_hex(&expected_framebuffer(true));
        assert_eq!(json["memory"][0]["sha256"], expected_digest);

        let fields = json["fields"].as_array().unwrap();
        assert_eq!(fields.len(), 3);
        for field in fields {
            assert_eq!(field["outcome"], "field");
            assert_eq!(field["scanout"]["width"], WIDTH);
            assert_eq!(field["scanout"]["height"], HEIGHT);
            assert_eq!(field["vi_memory"]["physical"], "0x00100000");
            assert_eq!(field["vi_memory"]["length"], 307_200);
            assert_eq!(field["vi_memory"]["sha256"], expected_digest);
        }
        // The guest draws once before it programs the VI, so every field
        // shows the same picture.
        let digest = &fields[2]["scanout"]["rgb_sha256"];
        assert_eq!(&fields[1]["scanout"]["rgb_sha256"], digest);
        assert_eq!(&fields[0]["scanout"]["rgb_sha256"], digest);

        let bytes = std::fs::read(&picture).unwrap();
        let (width, height, rgb) = ppm(&bytes);
        assert_eq!((width, height), (WIDTH, HEIGHT));
        assert_eq!(&sha256_hex(rgb), digest.as_str().unwrap());
        // Only the upper five bits of each channel are specified for 5-bit
        // sources; sample away from the rectangle's edges.
        let pixel = |x: u32, y: u32| {
            let at = 3 * (y * WIDTH + x) as usize;
            [rgb[at] >> 3, rgb[at + 1] >> 3, rgb[at + 2] >> 3]
        };
        for (x, y) in [(160, 80), (80, 40), (240, 120)] {
            assert_eq!(pixel(x, y), [31, 0, 0], "inside at ({x}, {y})");
        }
        for (x, y) in [(20, 20), (400, 80), (160, 200), (600, 220)] {
            assert_eq!(pixel(x, y), [0, 31, 0], "outside at ({x}, {y})");
        }

        // Placement follows the VI timing registers through paraLLEl-RDP's VI at
        // the pinned 388d70f (`parallel-rdp/video_interface.cpp`, matched there
        // to its reference renderer): scanout line (V_START - 34) / 2 = 1 shows
        // framebuffer line 0, (V_END - V_START) / 2 = 237 lines are shown, and an
        // H_START at the NTSC offset 108 starts the window at column 0. The
        // blanked columns at the window's edges are not counted, as in
        // `pinch64-rdp/tests/vi_scanout.rs`. This is renderer reference behavior,
        // not hardware evidence; it pins that the guest's VI registers reach the
        // scanout.
        let black = [0, 0, 0];
        for x in [0, 320, 639] {
            assert_eq!(pixel(x, 0), black, "line 0 above V_START at x {x}");
            assert_eq!(pixel(x, 238), black, "below V_END at x {x}");
            assert_eq!(pixel(x, 239), black, "below V_END at x {x}");
        }
        for y in [1, 120, 237] {
            for x in [16, 624] {
                assert_eq!(pixel(x, y), [0, 31, 0], "shown at ({x}, {y})");
            }
        }
        // The rectangle's framebuffer rows 32..=127 appear one line lower.
        for (y, inside) in [(32, false), (33, true), (128, true), (129, false)] {
            let expected = if inside { [31, 0, 0] } else { [0, 31, 0] };
            assert_eq!(pixel(64, y), expected, "rectangle edge at line {y}");
            assert_eq!(pixel(255, y), expected, "rectangle edge at line {y}");
        }
        assert_eq!(pixel(63, 80), [0, 31, 0], "no horizontal shift");
        assert_eq!(pixel(256, 80), [0, 31, 0], "no horizontal shift");

        // Restore after the first scanout and compare the remaining fields
        // against the uninterrupted fill and scanout checks above.
        let (output, mut again) = run_json(
            &rom,
            &[
                "--fields",
                "3",
                "--render",
                "--rdp-draws",
                "--roundtrip-after",
                "1",
                "--replay-trace",
                "--memory",
                FRAMEBUFFER,
                "--vi-memory",
                "307200",
            ],
        );
        assert!(output.status.success(), "{again}");
        assert!(json.get("roundtrip").is_none());
        assert_restored_roundtrip(&mut again, 1);
        // Build the desktop's XRGB8888 byte stream directly from the exported PPM.
        let xrgb: Vec<_> = rgb
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[2], p[1], p[0], 0])
            .collect();
        let video = format!("{width}x{height}:{}", sha256_hex(&xrgb));
        for (index, field) in again["fields"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .enumerate()
        {
            let trace = field
                .as_object_mut()
                .unwrap()
                .remove("replay_trace")
                .unwrap();
            let words: Vec<_> = trace.as_str().unwrap().split_whitespace().collect();
            assert_eq!(words[0], index.to_string());
            assert_eq!(words[2..], [video.as_str(), "-"]);
            if index == 2 {
                assert_eq!(words[1], json["state_digest"].as_str().unwrap());
            }
        }
        assert_eq!(again["fields"], json["fields"]);
        assert_eq!(again["memory"], json["memory"]);
        assert_eq!(again["state_digest"], json["state_digest"]);
    }

    #[test]
    fn a_blank_vi_writes_no_scanout_but_still_reports() {
        // No VI: nothing is scanned out, so --scanout cannot be written, but
        // the report is complete and the command fails.
        let scratch = Scratch::new("noscan");
        let rom = scratch.file("idle.z64", &image(&IDLE, &[]));
        let picture = scratch.0.join("none.ppm");
        let (output, json) = run_json(
            &rom,
            &[
                "--fields",
                "1",
                "--render",
                "--scanout",
                picture.to_str().unwrap(),
            ],
        );
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(json["fields"][0]["outcome"], "no_field");
        assert_eq!(json["scanout_written"], false);
        assert!(!picture.exists());
    }
}

const SRAM_BYTES: usize = 32 * 1024;
/// RDRAM buffer for the SRAM word, after the payload.
const SRAM_BUFFER: u32 = 0xc00;

fn pi_wait() -> [u32; 6] {
    [
        0x8d0c_0010, // poll PI_STATUS.DMA_BUSY
        0x318c_0001,
        0x1580_fffd,
        0,
        0x340c_0002,
        0xad0c_0010, // clear the PI interrupt
    ]
}

/// Add one to the first SRAM word through PI DMA, as in
/// `pinch64-desktop/tests/cartridge.rs`. Erased SRAM reads all ones, so a
/// blank board's word becomes zero.
fn count_sram() -> Vec<u32> {
    let mut code = vec![
        0x3c08_a460,               // lui t0, PI
        0x3c09_0800,               // t1 = SRAM, PI address 0x0800_0000
        0x340a_0000 | SRAM_BUFFER, // t2 = RDRAM buffer
        0x340b_0003,               // t3 = four bytes minus one
        0xad0a_0000,               // PI_DRAM_ADDR
        0xad09_0004,               // PI_CART_ADDR
        0xad0b_000c,               // PI_WR_LEN copies SRAM to RDRAM
    ];
    code.extend(pi_wait());
    code.extend([
        0x3c0d_a000,               // t5 = uncached RDRAM
        0x8dae_0000 | SRAM_BUFFER, // lw t6, buffer
        0x25ce_0001,               // addiu t6, t6, 1
        0xadae_0000 | SRAM_BUFFER, // sw t6, buffer
        0xad0a_0000,               // PI_DRAM_ADDR
        0xad09_0004,               // PI_CART_ADDR
        0xad0b_0008,               // PI_RD_LEN copies RDRAM to SRAM
    ]);
    code.extend(pi_wait());
    code
}

/// The SRAM counter, then the VI, on a board the header declares as 32 KiB
/// SRAM through libdragon's header extension.
fn sram_counter_image() -> Vec<u8> {
    let mut rom = image(&[count_sram(), video(), IDLE.to_vec()].concat(), &[]);
    rom[0x3c..0x40].copy_from_slice(b"EDE\x30");
    rom
}

/// SRAM whose first word is `word` and whose other bytes are erased.
fn sram_with(word: u32) -> Vec<u8> {
    let mut sram = vec![0xff; SRAM_BYTES];
    sram[..4].copy_from_slice(&word.to_be_bytes());
    sram
}

#[test]
fn a_memory_objective_carries_progress_into_a_cold_scripted_run() {
    let scratch = Scratch::new("memory-objective-save");
    let rom = scratch.file("counter.z64", &sram_counter_image());
    let first = scratch.0.join("first.sav");
    let second = scratch.0.join("second.sav");
    let program = sha256_hex(&sram_counter_image());
    let blank = scratch.file(
        "blank.script",
        format!("program {program}\nstart boot\n0 0x0 0 0\nend 16\n").as_bytes(),
    );
    // The guest reads erased SRAM (-1), increments it to zero, writes it
    // through PI DMA and only then starts VI. The first request observes
    // that completed guest operation, rather than counting 16 requests.
    let (output, first_run) = run_json(
        &rom,
        &[
            "--fields",
            "16",
            "--until-memory",
            "0xc00:00000000",
            "--input",
            blank.to_str().unwrap(),
            "--save-out",
            first.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{first_run}");
    assert_eq!(first_run["fields"].as_array().unwrap().len(), 1);
    assert_eq!(
        first_run["memory_objective"],
        serde_json::json!({
            "physical": "0x00000C00", "expected": "00000000", "actual": "00000000",
            "matched": true, "status": "matched", "after_request": 1,
            "ticks": first_run["fields"][0]["ticks"],
        })
    );
    assert_eq!(first_run["save"]["busy"], false);
    assert_eq!(std::fs::read(&first).unwrap(), sram_with(0));

    let seed = sha256_hex(&sram_with(0));
    let resumed = scratch.file(
        "resumed.script",
        format!("program {program}\nstart boot save {seed}\n0 0x0 0 0\nend 16\n").as_bytes(),
    );
    let (output, mut cold) = run_json(
        &rom,
        &[
            "--fields",
            "16",
            "--until-memory",
            "3072:00000001",
            "--input",
            resumed.to_str().unwrap(),
            "--save",
            first.to_str().unwrap(),
            "--save-out",
            second.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{cold}");
    assert_eq!(cold["fields"].as_array().unwrap().len(), 1);
    assert_eq!(cold["memory_objective"]["actual"], "00000001");
    assert_eq!(cold["memory_objective"]["status"], "matched");
    assert_eq!(cold["save"]["busy"], false);
    assert_eq!(
        std::fs::read(&first).unwrap(),
        sram_with(0),
        "input is untouched"
    );
    assert_eq!(std::fs::read(&second).unwrap(), sram_with(1));

    // Observing the marker must not advance the machine or change any of
    // the existing report: compare an ordinary one-request run from seed 0.
    let check = scratch.0.join("check.sav");
    let (output, ordinary) = run_json(
        &rom,
        &[
            "--fields",
            "1",
            "--input",
            resumed.to_str().unwrap(),
            "--save",
            first.to_str().unwrap(),
            "--save-out",
            check.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{ordinary}");
    cold.as_object_mut().unwrap().remove("memory_objective");
    cold["requested_fields"] = 1.into();
    assert_eq!(cold, ordinary);
    assert_eq!(std::fs::read(check).unwrap(), sram_with(1));
}

#[test]
fn a_memory_objective_fails_for_an_unmet_or_unobservable_marker() {
    let scratch = Scratch::new("memory-objective-failure");
    let rom = scratch.file("counter.z64", &sram_counter_image());
    for (marker, status, requests, actual) in [
        (
            "0xc00:00000001",
            "budget_exhausted",
            2,
            serde_json::json!("00000000"),
        ),
        // PI status is not side-effect-free RDRAM; never issue a guest MMIO read.
        ("0x04600010:00000000", "unobservable", 1, Value::Null),
    ] {
        let (output, json) = run_json(&rom, &["--fields", "2", "--until-memory", marker]);
        assert_eq!(output.status.code(), Some(1), "{json}");
        assert_eq!(json["memory_objective"]["status"], status);
        assert_eq!(json["memory_objective"]["actual"], actual);
        assert_eq!(json["memory_objective"]["matched"], false);
        assert_eq!(json["memory_objective"]["after_request"], requests);
        assert_eq!(json["fields"].as_array().unwrap().len(), requests);
        assert!(String::from_utf8_lossy(&output.stderr).contains(status));
    }
}

#[test]
fn a_matching_memory_marker_does_not_hide_a_halt() {
    let scratch = Scratch::new("memory-objective-halt");
    let rom = scratch.file("rect.z64", &rectangle_image());
    // The CPU fills green before the unsupported DPC_END write, so the
    // witness exists. That does not turn a halted request into success.
    let (output, json) = run_json(&rom, &["--fields", "2", "--until-memory", "0x100000:07C1"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(json["memory_objective"]["expected"], "07c1");
    assert_eq!(json["memory_objective"]["actual"], "07c1");
    assert_eq!(json["memory_objective"]["matched"], true);
    assert_eq!(json["memory_objective"]["status"], "halted");
    assert_eq!(json["memory_objective"]["after_request"], 1);
    assert_eq!(json["halt"]["kind"], "unsupported_address");
}

#[test]
fn roundtrip_requires_a_request_after_the_restore_boundary() {
    let scratch = Scratch::new("roundtrip-boundary");
    let rom = scratch.file("idle.z64", &image(&IDLE, &[]));
    let output = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "2",
        "--roundtrip-after",
        "2",
        rom.to_str().unwrap(),
    ]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--roundtrip-after"), "{stderr}");

    // The compatibility IPL3 copies the idle loop to 0x400. The marker is
    // present after the first request, so there is no next request to resume.
    for after_request in [1, 2] {
        let (output, report) = run_json(
            &rom,
            &[
                "--fields",
                "3",
                "--roundtrip-after",
                &after_request.to_string(),
                "--until-memory",
                "0x400:1000ffff",
            ],
        );
        assert_eq!(output.status.code(), Some(1), "{report}");
        assert_eq!(report["memory_objective"]["status"], "matched");
        assert_eq!(report["fields"].as_array().unwrap().len(), 1);
        assert_eq!(report["roundtrip"]["after_request"], after_request);
        assert_eq!(report["roundtrip"]["status"], "not_reached");
        assert!(report["roundtrip"].get("bytes").is_none());
        assert!(report["roundtrip"].get("sha256").is_none());
    }
}

#[test]
fn memory_objective_usage_is_bounded_and_unambiguous() {
    let scratch = Scratch::new("memory-objective-usage");
    let rom = scratch.file("counter.z64", &sram_counter_image());
    let overlong = format!("0xc00:{}", "00".repeat(65));
    for marker in [
        "0xc00",
        "0xc00:",
        "0xc00:0",
        "0xc00:xx",
        "0xc00:0x00",
        "0xffffffff:0000",
        &overlong,
    ] {
        let output = pinch64(&[
            "cartridge",
            "run",
            "--fields",
            "1",
            "--until-memory",
            marker,
            rom.to_str().unwrap(),
        ]);
        assert_eq!(output.status.code(), Some(2), "{marker}");
        assert!(output.stdout.is_empty());
    }
    let output = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "1",
        "--until-memory",
        "0xc00:00",
        "--is-viewer",
        "--until-output",
        "done",
        rom.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot be used"));
    let output = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "8",
        "--until-memory",
        "0xc00:00000000",
        rom.to_str().unwrap(),
    ]);
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    let objective: Value = serde_json::from_str(
        text.lines()
            .find_map(|line| line.strip_prefix("Memory objective "))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(objective["status"], "matched");
    assert_eq!(objective["after_request"], 1);
}

#[test]
fn save_output_distinguishes_a_pending_flash_erase_from_committed_bytes() {
    let scratch = Scratch::new("busy-flash");
    let mut code = video();
    code.push(0x3c08_a801); // FlashRAM command port
    code.extend(store(0, 0x3c00_0000)); // chip erase
    code.extend(store(0, 0x7800_0000)); // confirm
    code.extend(IDLE);
    let mut rom = image(&code, &[]);
    rom[0x3c..0x40].copy_from_slice(b"EDE\x50");
    let rom = scratch.file("erase.z64", &rom);
    let seed = vec![0x31; 128 * 1024];
    let input = scratch.file("seed.sav", &seed);
    // The 300 ms erase spans about 18 NTSC fields. Exporting the board
    // before completion must neither finish it nor hide the pending work.
    for (fields, busy, expected) in [
        ("4", true, seed.clone()),
        ("26", false, vec![0xff; seed.len()]),
    ] {
        let path = scratch.0.join(format!("{fields}.sav"));
        let (output, json) = run_json(
            &rom,
            &[
                "--fields",
                fields,
                "--save",
                input.to_str().unwrap(),
                "--save-out",
                path.to_str().unwrap(),
            ],
        );
        assert!(output.status.success(), "{json}");
        assert_eq!(json["save_written"], true);
        assert_eq!(json["save"]["busy"], busy);
        assert_eq!(json["save"]["final_sha256"], sha256_hex(&expected).as_str());
        assert!(std::fs::read(path).unwrap() == expected);
    }
    assert!(std::fs::read(input).unwrap() == seed);
    let text = pinch64(&["cartridge", "run", "--fields", "4", rom.to_str().unwrap()]);
    assert!(text.status.success());
    assert!(
        String::from_utf8(text.stdout)
            .unwrap()
            .contains("Save operation unfinished")
    );
}

#[test]
fn the_save_board_is_reported_and_carried_through_files() {
    let scratch = Scratch::new("save");
    let rom = scratch.file("counter.z64", &sram_counter_image());
    let first = scratch.0.join("first.sav");
    let (output, json) = run_json(
        &rom,
        &["--fields", "2", "--save-out", first.to_str().unwrap()],
    );
    assert!(output.status.success(), "{json}");
    let save = &json["save"];
    assert_eq!(save["kind"], "sram");
    assert_eq!(json.get("eeprom_activity"), Some(&Value::Null));
    assert_eq!(save["busy"], false);
    assert_eq!(save["bytes"], SRAM_BYTES);
    assert_eq!(save["initial_sha256"], sha256_hex(&sram_with(!0)).as_str());
    assert_eq!(save["final_sha256"], sha256_hex(&sram_with(0)).as_str());
    assert_eq!(save["changed"], true);
    assert_eq!(json["save_written"], true);
    assert_eq!(std::fs::read(&first).unwrap(), sram_with(0));

    // The written file boots the next run, which counts on from it.
    let second = scratch.0.join("second.sav");
    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "2",
            "--save",
            first.to_str().unwrap(),
            "--save-out",
            second.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{json}");
    assert_eq!(
        json["save"]["initial_sha256"],
        sha256_hex(&sram_with(0)).as_str()
    );
    assert_eq!(
        json["save"]["final_sha256"],
        sha256_hex(&sram_with(1)).as_str()
    );
    assert_eq!(
        std::fs::read(&first).unwrap(),
        sram_with(0),
        "--save is only read"
    );
    assert_eq!(std::fs::read(&second).unwrap(), sram_with(1));

    // Text reports the same digests.
    let output = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "1",
        "--save",
        second.to_str().unwrap(),
        rom.to_str().unwrap(),
    ]);
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    let line = format!(
        "Save sram {SRAM_BYTES} bytes initial {} final {}",
        sha256_hex(&sram_with(1)),
        sha256_hex(&sram_with(2))
    );
    assert!(text.lines().any(|l| l == line), "{text}");
}

#[test]
fn save_files_need_a_matching_save_board() {
    let scratch = Scratch::new("save-board");
    // No save board: nothing to report, --save-out fails, --save is refused.
    let green = scratch.file("green.z64", &green_image());
    let out = scratch.0.join("unused.sav");
    let (output, json) = run_json(
        &green,
        &["--fields", "1", "--save-out", out.to_str().unwrap()],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(json["save"], Value::Null);
    assert_eq!(json.get("eeprom_activity"), Some(&Value::Null));
    assert_eq!(json["save_written"], false);
    assert!(!out.exists());
    assert!(String::from_utf8_lossy(&output.stderr).contains("no recognized save board"));
    let sram = scratch.file("board.sav", &sram_with(0));
    let output = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "1",
        "--save",
        sram.to_str().unwrap(),
        green.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("no supported save configuration"));

    // A file of the wrong size for the board is refused before boot.
    let counter = scratch.file("counter.z64", &sram_counter_image());
    let short = scratch.file("short.sav", &[0; 512]);
    let output = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "1",
        "--save",
        short.to_str().unwrap(),
        counter.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains(&format!("requires {SRAM_BYTES} bytes, received 512"))
    );
    // One byte past the largest board is refused before it is read whole.
    let long = scratch.file("long.sav", &vec![0; 128 * 1024 + 1]);
    let output = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "1",
        "--save",
        long.to_str().unwrap(),
        counter.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("read limit"));

    // The output may not overwrite the input.
    let kept = scratch.file("kept.sav", &sram_with(7));
    let respelled = scratch.0.join(".").join("kept.sav");
    let output = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "1",
        "--save",
        kept.to_str().unwrap(),
        "--save-out",
        respelled.to_str().unwrap(),
        counter.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--save and --save-out both name"));
    assert_eq!(std::fs::read(&kept).unwrap(), sram_with(7));

    // A failed write is reported with the rest of the run.
    let directory = scratch.0.join("directory.sav");
    std::fs::create_dir(&directory).unwrap();
    let (output, json) = run_json(
        &counter,
        &["--fields", "1", "--save-out", directory.to_str().unwrap()],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--save-out "));
    assert_eq!(json["save_written"], false);
    assert_eq!(json["save"]["kind"], "sram");
}

#[test]
fn an_eeprom_board_the_guest_leaves_alone_is_reported_unchanged() {
    let scratch = Scratch::new("eeprom");
    // Libdragon's header extension: 4 Kbit EEPROM. The guest never touches it.
    let mut rom = image(&[video(), IDLE.to_vec()].concat(), &[]);
    rom[0x3c..0x40].copy_from_slice(b"EDE\x10");
    let rom = scratch.file("eeprom.z64", &rom);
    let eeprom: Vec<u8> = (0..512).map(|i| i as u8).collect();
    let save = scratch.file("eeprom.sav", &eeprom);
    let (output, json) = run_json(&rom, &["--fields", "2", "--save", save.to_str().unwrap()]);
    assert!(output.status.success(), "{json}");
    assert_eq!(json["save"]["kind"], "eeprom");
    assert_eq!(json["save"]["bytes"], 512);
    assert_eq!(json["save"]["initial_sha256"], sha256_hex(&eeprom).as_str());
    assert_eq!(json["save"]["final_sha256"], sha256_hex(&eeprom).as_str());
    assert_eq!(json["save"]["changed"], false);
    assert_eq!(json["save_written"], false);
    assert_eq!(
        json["eeprom_activity"],
        serde_json::json!({"writes_accepted": 0, "writes_busy": 0, "reads_busy": 0})
    );
    let output = pinch64(&["cartridge", "run", "--fields", "1", rom.to_str().unwrap()]);
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(!text.contains("EEPROM contention"), "{text}");
}

/// Exchange the Joybus frame at `frame`, leaving the reply at `reply`.
fn joybus_exchange(frame: u32, reply: u32) -> Vec<u32> {
    let mut code = vec![
        0x3c08_a480, // t0 = SI
        0x3c0a_1fc0,
        0x354a_07c0, // t2 = PIF RAM
    ];
    let wait = [
        0x8d09_0018, // poll SI busy bits
        0x3129_0003,
        0x1520_fffd,
        0,
        0xad00_0018, // acknowledge SI
    ];
    code.extend([0x3409_0000 | frame, 0xad09_0000, 0xad0a_0010]); // WR64B
    code.extend(wait);
    code.extend([0x3409_0000 | reply, 0xad09_0000, 0xad0a_0004]); // RD64B
    code.extend(wait);
    code
}

#[test]
fn eeprom_contention_is_reported_after_programming_finishes() {
    let scratch = Scratch::new("eeprom-contention");
    const WRITE_FIRST: u32 = RDP_LIST;
    const WRITE_SECOND: u32 = WRITE_FIRST + 64;
    const READ_FIRST: u32 = WRITE_SECOND + 64;
    const REPLY: u32 = READ_FIRST + 64;
    const DATA: [u8; 8] = [0x81, 0x29, 0xa3, 0x46, 0xac, 0xe0, 0x7b, 0x12];

    // Four empty channels precede each EEPROM command. Each frame ends with
    // the PIF configure bit at byte 63. On the timed board only the first
    // write can program before the next request.
    let mut frames = [0; 3 * 64];
    for (frame, block) in frames.as_chunks_mut::<64>().0[..2].iter_mut().zip([0, 1]) {
        frame[4..8].copy_from_slice(&[10, 1, 5, block]);
        frame[8..16].copy_from_slice(&DATA);
        frame[17] = 0xfe;
        frame[63] = 1;
    }
    frames[2 * 64 + 4..2 * 64 + 8].copy_from_slice(&[2, 8, 4, 0]);
    frames[2 * 64 + 16] = 0xfe;
    frames[2 * 64 + 63] = 1;
    let frames: Vec<u32> = frames
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(u32::from_be_bytes)
        .collect();

    let mut code = joybus_exchange(WRITE_FIRST, REPLY);
    code.extend(joybus_exchange(WRITE_SECOND, REPLY));
    code.extend(joybus_exchange(READ_FIRST, REPLY));
    code.extend(video());
    code.extend(IDLE);
    let mut rom = image(&code, &frames);
    rom[0x3c..0x40].copy_from_slice(b"EDE\x10");
    let rom = scratch.file("contended.z64", &rom);

    // Two fields leave time for the first write to commit after the guest idles.
    let (output, json) = run_json(&rom, &["--fields", "2"]);
    assert!(output.status.success(), "{json}");
    assert_eq!(
        json["eeprom_activity"],
        serde_json::json!({"writes_accepted": 1, "writes_busy": 1, "reads_busy": 1})
    );
    assert_eq!(json["save"]["busy"], false);
    let mut expected = [0xff; 512];
    expected[..8].copy_from_slice(&DATA);
    assert_eq!(json["save"]["final_sha256"], sha256_hex(&expected).as_str());

    let output = pinch64(&["cartridge", "run", "--fields", "2", rom.to_str().unwrap()]);
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        text.contains(
            "EEPROM contention recorded (writes accepted 1, writes busy 1, reads busy 1)"
        )
    );

    // Explicit buffering accepts the second block and answers the read
    // before the normal programming interval would have elapsed.
    assert!(json.get("buffered_eeprom").is_none());
    let out = scratch.0.join("buffered.sav");
    let reply = format!("{}:8", REPLY + 8);
    let (output, buffered) = run_json(
        &rom,
        &[
            "--fields",
            "2",
            "--buffered-eeprom",
            "--memory",
            &reply,
            "--save-out",
            out.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{buffered}");
    assert_eq!(buffered["buffered_eeprom"], true);
    assert_eq!(buffered["cartridge_sha256"], json["cartridge_sha256"]);
    assert_eq!(
        buffered["eeprom_activity"],
        serde_json::json!({"writes_accepted": 2, "writes_busy": 0, "reads_busy": 0})
    );
    assert_eq!(buffered["memory"][0]["sha256"], sha256_hex(&DATA).as_str());
    expected[8..16].copy_from_slice(&DATA);
    assert_eq!(std::fs::read(&out).unwrap(), expected);
    let seed = sha256_hex(&expected);
    let input = scratch.file(
        "buffered.input",
        format!("start boot buffered-eeprom save {seed}\n0 0x0 0 0\nend 2\n").as_bytes(),
    );
    let mut args = vec![
        "--fields",
        "2",
        "--save",
        out.to_str().unwrap(),
        "--input",
        input.to_str().unwrap(),
    ];
    let refused = scratch.0.join("refused.sav");
    assert_startup_error(
        &rom,
        &[&args[..], &["--save-out", refused.to_str().unwrap()]].concat(),
        "input",
    );
    assert!(!refused.exists());
    args.push("--buffered-eeprom");
    let (output, cold) = run_json(&rom, &args);
    assert!(output.status.success(), "{cold}");
    assert_eq!(cold["save"]["initial_sha256"], seed.as_str());
    assert_eq!(cold["save"]["changed"], false);
    assert_eq!(std::fs::read(&out).unwrap(), expected);
}

#[test]
fn buffering_cannot_add_a_save_board() {
    let scratch = Scratch::new("no-eeprom");
    let rom = scratch.file("plain.z64", &green_image());
    let error = assert_startup_error(&rom, &["--fields", "1", "--buffered-eeprom"], "boot");
    assert!(String::from_utf8_lossy(&error.stderr).contains("homebrew image declaring"));
}

/// Where the four-port poll frame sits and where its reply lands.
const POLL_FRAME: u32 = RDP_LIST;
const REPLY: u32 = 0xb40;

fn poll_four_ports() -> Vec<u32> {
    joybus_exchange(POLL_FRAME, REPLY)
}

/// Ports 1–4 each send one byte and receive four, command 0x01 (read
/// buttons); then the end marker and the PIF configure bit (N64brew Joybus
/// and PIF-NUS).
fn poll_frame() -> Vec<u32> {
    let mut bytes = [0u8; 64];
    for packet in bytes[..28].as_chunks_mut::<7>().0 {
        packet[..3].copy_from_slice(&[1, 4, 1]);
    }
    bytes[28] = 0xfe;
    bytes[63] = 1;
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(u32::from_be_bytes)
        .collect()
}

fn controller_image() -> Vec<u8> {
    // Prime REPLY before the short first VI field, then poll continuously.
    let mut code = poll_four_ports();
    code.extend(video());
    let top = code.len();
    code.extend(poll_four_ports());
    let back = top as i32 - code.len() as i32 - 1;
    code.extend([0x1000_0000 | (back as u32 & 0xffff), 0]);
    image(&code, &poll_frame())
}

#[test]
fn controller_poll_reports_contain_only_the_current_requests_replies() {
    let scratch = Scratch::new("controller-polls");
    // Read all four ports once before enabling VI, then leave SI alone.
    let code = [poll_four_ports(), video(), IDLE.to_vec()].concat();
    let rom = scratch.file("poll-once.z64", &image(&code, &poll_frame()));
    let input = scratch.file(
        "poll.script",
        b"0 0x8000 -2 9\n0 port 3 0x1000 5 -7\n1 0x4000 1 2\n",
    );
    let range = format!("{REPLY:#x}:28");
    let args = [
        "--fields",
        "2",
        "--memory",
        &range,
        "--input",
        input.to_str().unwrap(),
    ];
    let (output, mut observed) =
        run_json(&rom, &[args.as_slice(), &["--controller-polls"]].concat());
    assert!(output.status.success(), "{observed}");
    let fields = observed["fields"].as_array_mut().unwrap();
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[0]["outcome"], "field");
    assert_eq!(fields[1]["outcome"], "field");
    let first = fields[0].as_object_mut().unwrap().remove("polls").unwrap();
    let second = fields[1].as_object_mut().unwrap().remove("polls").unwrap();

    // Command 0x01 returns the buttons big-endian and the stick as signed bytes.
    let first = first.as_array().unwrap();
    assert_eq!(first.len(), 4);
    assert_eq!(first[0]["bytes"], serde_json::json!([0x80, 0, 0xfe, 9]));
    assert_eq!(first[1], Value::Null);
    assert_eq!(first[2]["bytes"], serde_json::json!([0x10, 0, 5, 0xf9]));
    assert_eq!(first[3], Value::Null);
    let field_ticks = fields[0]["ticks"].as_u64().unwrap();
    for port in [&first[0], &first[2]] {
        assert_eq!(port["count"], 1);
        assert!(port.get("first").is_none());
        let ticks = port["guest_ticks"].as_u64().unwrap();
        assert!((1..=field_ticks).contains(&ticks), "{port}");
    }
    // The second request changes the scripted input without issuing a poll.
    assert_eq!(second, serde_json::json!([null, null, null, null]));

    let (output, baseline) = run_json(&rom, &args);
    assert!(output.status.success(), "{baseline}");
    assert_eq!(observed, baseline);
}

#[test]
fn repeated_polls_report_the_count_and_both_ends_of_the_request() {
    let scratch = Scratch::new("repeated-polls");
    // Exactly three WR64B/RD64B pairs before VI starts. No more SI activity.
    let code = [poll_four_ports().repeat(3), video(), IDLE.to_vec()].concat();
    let rom = scratch.file("poll-three.z64", &image(&code, &poll_frame()));
    let args = ["--fields", "2", "--roundtrip-after", "1"];
    let (output, mut observed) =
        run_json(&rom, &[args.as_slice(), &["--controller-polls"]].concat());
    assert!(output.status.success(), "{observed}");
    let fields = observed["fields"].as_array_mut().unwrap();
    let replies = fields[0].as_object_mut().unwrap().remove("polls").unwrap();
    let pad = &replies[0];
    assert_eq!(pad["count"], 3);
    assert_eq!(pad["first"]["bytes"], serde_json::json!([0, 0, 0, 0]));
    assert_eq!(pad["bytes"], serde_json::json!([0, 0, 0, 0]));
    let first = pad["first"]["guest_ticks"].as_u64().unwrap();
    let last = pad["guest_ticks"].as_u64().unwrap();
    assert!(first < last && last <= fields[0]["ticks"].as_u64().unwrap());
    let after = fields[1].as_object_mut().unwrap().remove("polls").unwrap();
    assert_eq!(after, serde_json::json!([null, null, null, null]));

    // Compare the entire report, including the encoded snapshot digest.
    let (output, baseline) = run_json(&rom, &args);
    assert!(output.status.success(), "{baseline}");
    assert_eq!(observed, baseline);
}

#[test]
fn poll_input_waits_for_the_first_read() {
    let scratch = Scratch::new("poll-gap");
    // Delay the first poll past the short first VI field.
    let delay = [0x3c0b_0001, 0x256b_ffff, 0x1560_fffe, 0];
    let code = [video(), delay.to_vec(), poll_four_ports(), IDLE.to_vec()].concat();
    let bytes = image(&code, &poll_frame());
    let rom = scratch.file("gap.z64", &bytes);
    let text = format!(
        "poll-input-v1\nprogram {}\nstart boot\n0 0x1000 0 0\n1 0x8000 0 0\nend 2\n",
        sha256_hex(&bytes)
    );
    let file = scratch.file("gap.poll", text.as_bytes());
    let (out, r) = run_json(
        &rom,
        &["--fields", "2", "--poll-input", file.to_str().unwrap()],
    );
    assert!(out.status.success(), "{r}");
    assert_eq!(r["input"]["consumed"], 1);
    assert_eq!(r["fields"][0]["polls"][0], Value::Null);
    assert_eq!(
        r["fields"][1]["polls"][0]["bytes"],
        serde_json::json!([16, 0, 0, 0])
    );
    assert!(
        !run_json(&rom, &["--fields", "2", "--input", file.to_str().unwrap()])
            .0
            .status
            .success()
    );
}

#[test]
fn poll_input_follows_reads_and_keeps_the_failed_request() {
    let scratch = Scratch::new("poll-input");
    // Two identical reads before the first field, then one after the
    // short first field. The final request has no SI traffic.
    let delay = [0x3c0b_0001, 0x256b_ffff, 0x1560_fffe, 0];
    let code = [
        poll_four_ports().repeat(2),
        video(),
        delay.to_vec(),
        poll_four_ports(),
        IDLE.to_vec(),
    ]
    .concat();
    let bytes = image(&code, &poll_frame());
    let rom = scratch.file("reads.z64", &bytes);
    let header = format!(
        "poll-input-v1\nprogram {}\nstart boot\n",
        sha256_hex(&bytes)
    );
    let run = |text: &str| {
        let file = scratch.file("input.poll", text.as_bytes());
        run_json(
            &rom,
            &["--fields", "3", "--poll-input", file.to_str().unwrap()],
        )
    };
    let text = format!("{header}2 0x8001 -2 9\n3 0x4000 1 -128\nend 4\n");
    let (out, r) = run(&text);
    assert!(out.status.success(), "{r}");
    assert_eq!(
        r["input"],
        serde_json::json!({"source":"poll_script","script_sha256":sha256_hex(text.as_bytes()),"consumed":3,"error":null})
    );
    let first = &r["fields"][0]["polls"][0];
    assert_eq!(first["count"], 2);
    assert_eq!(first["first"]["bytes"], serde_json::json!([0, 0, 0, 0]));
    assert_eq!(first["bytes"], first["first"]["bytes"]);
    assert_eq!(
        r["fields"][1]["polls"][0]["bytes"],
        serde_json::json!([128, 1, 254, 9])
    );
    assert_eq!(r["fields"][2]["polls"][0], Value::Null);
    let mut offered = [0; 60];
    offered[0] = 1;
    offered[20..25].copy_from_slice(&[1, 128, 1, 254, 9]);
    offered[40..45].copy_from_slice(&[1, 64, 0, 1, 128]);
    assert_eq!(r["input_sha256"], sha256_hex(&offered));
    for (body, requests, reason) in [
        ("1 0x1000 0 0\nend 3", 1, "distinct input at sample 1"),
        ("end 1", 1, "exhausted at sample 1"),
        ("end 2", 1, "request 1: poll input exhausted"),
        ("end 3", 2, "request 2: poll input exhausted"),
    ] {
        let (out, r) = run(&format!("{header}{body}"));
        assert!(!out.status.success());
        assert_eq!(r["fields"].as_array().unwrap().len(), requests);
        assert!(
            r["input"]["error"].as_str().unwrap().contains(reason),
            "{r}"
        );
        assert_eq!(r["fields"][0]["polls"][0], *first);
    }
    for invalid in [
        text.replace("poll-input-v1\n", ""),
        text.replace("start boot", "start boot expansion-pak"),
        text.replace(&sha256_hex(&bytes), &"0".repeat(64)),
        text.replace("start boot", ""),
        text.replace("end 4", ""),
        text.replace("end 4", "end 2049"),
        text.replace("end 4", "3 port 2 0 0 0\nend 4"),
        text.replace("2 0x8001 -2 9", "2 none"),
    ] {
        assert!(!run(&invalid).0.status.success(), "{invalid}");
    }
}

/// Even identical rows do not prove that the timing was the same. In
/// particular, boot starts on exact timing on either engine.
#[test]
fn a_timed_trace_checks_the_requested_profile_and_the_switch() {
    let scratch = Scratch::new("timed-trace");
    let rom = scratch.file("poll.z64", &controller_image());
    for (engine, other, profile) in [
        (
            &[][..],
            &["--fast"][..],
            exact_timing()["requested"].clone(),
        ),
        (&["--fast"][..], &[][..], fast_profile()),
    ] {
        let run = ["--fields", "3"];
        let (output, report) = run_json(&rom, &[&run[..], engine, &["--replay-trace"]].concat());
        assert!(output.status.success(), "{report}");
        let timing = &report["timing"];
        assert_eq!(timing["requested"], profile);
        // The documented extraction keeps the complete timing record
        // followed by the unchanged desktop rows.
        let rows = report["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["replay_trace"].as_str().unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        let trace = scratch.file("timed.trace", format!("{timing}\n{rows}\n").as_bytes());
        let check = ["--verify-trace", trace.to_str().unwrap()];
        let args = [&run[..], engine, &check, &["--roundtrip-after", "1"]].concat();
        let (output, replay) = run_json(&rom, &args);
        assert!(output.status.success(), "{replay}");
        assert_eq!(replay["verify_trace"]["result"], "complete");
        assert_eq!(replay["verify_trace"]["matched"], 3);
        assert_eq!(replay["trace_timing"], *timing);
        assert_eq!(replay["timing"], *timing);
        assert_eq!(replay["state_digest"], report["state_digest"]);

        let saved = scratch.0.join("refused.state");
        let out = format!("1={}", saved.display());
        let refused = |options: &[&str]| {
            let args = [&run[..], options, &check, &["--state-out", &out]].concat();
            let output = assert_startup_error(&rom, &args, "input");
            let message = String::from_utf8(output.stderr).unwrap();
            assert!(
                message.contains("--verify-trace") && message.contains("timing"),
                "{message}"
            );
            assert!(!saved.exists());
        };
        refused(other);

        // A different requested rule version with the very same rows.
        let mut later = timing.clone();
        later["requested"]["version"] = (profile["version"].as_u64().unwrap() + 1).into();
        std::fs::write(&trace, format!("{later}\n{rows}")).unwrap();
        refused(engine);

        if engine.is_empty() {
            continue;
        }
        // Same profile request and rows, but a different actual
        // switch point. The row at the divergence is byte-for-byte equal.
        let mut shifted = timing.clone();
        let switch = &mut shifted["effective"][1];
        assert_eq!(switch["profile"], fast_profile());
        let index = switch["request"].as_u64().unwrap();
        switch["ticks"] = (switch["ticks"].as_u64().unwrap() + 1).into();
        std::fs::write(&trace, format!("{shifted}\n{rows}")).unwrap();
        let (output, replay) = run_json(&rom, &args);
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(replay["trace_timing"], shifted);
        assert_eq!(replay["timing"], *timing);
        let verified = &replay["verify_trace"];
        assert_eq!(verified["result"], "diverged");
        assert_eq!(verified["matched"], index);
        let difference = &verified["divergence"];
        assert_eq!(difference["request"], index);
        assert_eq!(difference["columns"], serde_json::json!(["timing"]));
        assert_eq!(difference["expected"], difference["actual"]);
        assert_eq!(
            replay["fields"].as_array().unwrap().len(),
            index as usize + 1
        );
    }
}

#[test]
fn trace_metadata_and_rows_have_separate_limits_and_strict_formats() {
    let scratch = Scratch::new("trace-header");
    let rom = scratch.file("poll.z64", &controller_image());
    // A valid row and a possible recording that ended before handover.
    let row = format!("0 {} - -", "1".repeat(64));
    let mut recording = exact_timing();
    recording["requested"] = fast_profile();
    let header = recording.to_string();
    let refuse = |contents: &str| {
        let trace = scratch.file("bad.trace", contents.as_bytes());
        let args = [
            "--fields",
            "1",
            "--fast",
            "--verify-trace",
            trace.to_str().unwrap(),
        ];
        let output = assert_startup_error(&rom, &args, "input");
        String::from_utf8(output.stderr).unwrap()
    };
    for bad in [
        header.replace("\"schema\":1", "\"schema\":2"),
        header.replace("\"costs\":{}", "\"costs\":[]"),
        header.replace("\"line_fill_ticks\":44", "\"line_fill_ticks\":43"),
        header.replace("\"ticks\":0", "\"ticks\":1,\"ticks\":0"),
        header.replace("\"request\":0", "\"request\":0.0"),
        header.replace("\"boot\"", "\"restore\""),
        format!("{header:1024}"),
    ] {
        assert_ne!(bad, header);
        let message = refuse(&format!("{bad}\n{row}"));
        assert!(message.contains("timing"), "{message}");
    }
    for (prefix, line) in [(String::new(), 1), (format!("{header}\n"), 2)] {
        let message = refuse(&format!("{prefix}{}", row.replacen('0', "7", 1)));
        assert!(message.contains(&format!("line {line}:")), "{message}");
        let message = refuse(&format!("{prefix}{row:257}"));
        assert!(message.contains("limit"), "{message}");
    }
}

#[test]
fn a_recorded_trace_verifies_and_reports_the_first_changed_input() {
    let scratch = Scratch::new("verify-trace");
    let rom_bytes = controller_image();
    let rom = scratch.file("poll.z64", &rom_bytes);
    let script = |field_2: &str| {
        format!(
            "program {}\nstart boot\n0 0x1000 0 0\n1 port 3 0x8000 5 -7\n2 {field_2}\nend 4\n",
            sha256_hex(&rom_bytes)
        )
    };
    let recorded = scratch.file("recorded.script", script("0x8000 -2 9").as_bytes());
    let args = |input: &Path| {
        vec![
            "--fields".to_owned(),
            "4".to_owned(),
            "--input".to_owned(),
            input.to_str().unwrap().to_owned(),
        ]
    };
    fn strs(args: &[String]) -> Vec<&str> {
        args.iter().map(String::as_str).collect()
    }
    let recording = args(&recorded);
    let (output, json) = run_json(
        &rom,
        &[strs(&recording).as_slice(), &["--replay-trace"]].concat(),
    );
    assert!(output.status.success(), "{json}");
    let lines: Vec<String> = json["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field["replay_trace"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(lines.len(), 4);
    let trace = scratch.file("run.trace", (lines.join("\n") + "\n").as_bytes());
    let verify = |input: &Path, trace: &Path, extra: &[&str]| {
        let args = args(input);
        run_json(
            &rom,
            &[
                strs(&args).as_slice(),
                &["--verify-trace", trace.to_str().unwrap()],
                extra,
            ]
            .concat(),
        )
    };

    // The same recording matches every request, also across a restore.
    for extra in [&[][..], &["--roundtrip-after", "2"]] {
        let (output, json) = verify(&recorded, &trace, extra);
        assert!(output.status.success(), "{json}");
        assert_eq!(
            json["verify_trace"],
            serde_json::json!({"result": "complete", "requests": 4, "matched": 4, "divergence": null})
        );
        assert_eq!(json.get("trace_timing"), Some(&Value::Null));
        // Verification alone does not add trace lines to the report.
        assert!(json["fields"][0].get("replay_trace").is_none());
    }

    // Another button in request 2 changes the polled reply, so the state
    // digest differs there first and the run stops after that request.
    let changed = scratch.file("changed.script", script("0x4000 -2 9").as_bytes());
    let (output, json) = verify(&changed, &trace, &[]);
    assert_eq!(output.status.code(), Some(1), "{json}");
    let report = &json["verify_trace"];
    assert_eq!(report["result"], "diverged");
    assert_eq!(report["matched"], 2);
    assert_eq!(report["divergence"]["request"], 2);
    assert_eq!(
        report["divergence"]["columns"],
        serde_json::json!(["state"])
    );
    assert_eq!(report["divergence"]["expected"], lines[2].as_str());
    assert_eq!(json["fields"].as_array().unwrap().len(), 3);
    assert!(String::from_utf8_lossy(&output.stderr).contains("request 2 differs in state"));

    // The text report names the same request and both lines.
    let text = pinch64(
        &[
            ["cartridge", "run"].as_slice(),
            strs(&args(&changed)).as_slice(),
            &[
                "--verify-trace",
                trace.to_str().unwrap(),
                rom.to_str().unwrap(),
            ],
        ]
        .concat(),
    );
    let stdout = String::from_utf8(text.stdout).unwrap();
    assert!(stdout.contains("Verify timing unknown"), "{stdout}");
    assert!(
        stdout.contains("Verify diverged 2 of 4 requests matched"),
        "{stdout}"
    );
    assert!(
        stdout.contains(&format!("Verify expected {}", lines[2])),
        "{stdout}"
    );

    // A trace that does not hold exactly the requested fields, in order and
    // in the trace format, is refused before boot.
    let renumbered = lines[1].replacen('1', "5", 1);
    for (name, bad) in [
        ("short", lines[..3].join("\n")),
        (
            "long",
            [lines.clone(), vec![lines[3].replacen('3', "4", 1)]]
                .concat()
                .join("\n"),
        ),
        (
            "order",
            [&lines[0], &renumbered, &lines[2], &lines[3]]
                .map(String::as_str)
                .join("\n"),
        ),
        ("format", lines.join("\n").replace(" - ", " ? ")),
    ] {
        let bad = scratch.file(&format!("{name}.trace"), bad.as_bytes());
        let args = args(&recorded);
        assert_startup_error(
            &rom,
            &[
                strs(&args).as_slice(),
                &["--verify-trace", bad.to_str().unwrap()],
            ]
            .concat(),
            "input",
        );
    }
}

#[test]
fn a_movie_records_a_run_and_verifies_its_replay() {
    let scratch = Scratch::new("movie");
    let rom_bytes = controller_image();
    let rom = scratch.file("poll.z64", &rom_bytes);
    let input = scratch.file(
        "play.script",
        b"0 0x1000 0 0\n1 port 3 0x8000 5 -7\n1 port 4 0x0001 0 0\n2 0x8000 -2 9\n3 none\n3 port 2 0x0020 1 1\n",
    );
    let path = |name: &str| scratch.0.join(name).to_str().unwrap().to_owned();
    let movie = path("run.movie");
    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "4",
            "--input",
            input.to_str().unwrap(),
            "--replay-trace",
            "--movie-out",
            &movie,
        ],
    );
    assert!(output.status.success(), "{json}");
    let text = std::fs::read_to_string(&movie).unwrap();
    assert_eq!(
        json["movie_out"],
        serde_json::json!({"requests": 4, "written": true, "sha256": sha256_hex(text.as_bytes())})
    );
    // The movie names the build, rendering and start, then the script the
    // run used and the trace rows it reported.
    let rows: Vec<&str> = json["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field["replay_trace"].as_str().unwrap())
        .collect();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "pinch64-movie 2");
    assert!(
        lines[1].starts_with("core ") && lines[1].len() == 69,
        "{text}"
    );
    assert_eq!(
        lines[2..14],
        [
            "render off",
            // The test header declares no save, a North American game and
            // no clock.
            "cartridge save none television ntsc clock no",
            &format!("program {}", sha256_hex(&rom_bytes)),
            "start boot",
            "0 0x1000 0 0",
            "1 port 3 0x8000 5 -7",
            "1 port 4 0x0001 0 0",
            "2 0x8000 -2 9",
            "3 none",
            "3 port 2 0x0020 1 1",
            "end 4",
            "trace",
        ]
    );
    assert_eq!(lines[14..], rows);

    // The movie alone drives the same run, also across a restore, and every
    // request matches. The report names the movie and the core builds.
    for extra in [&[][..], &["--roundtrip-after", "2"], &["--fields", "4"]] {
        let (output, json) = run_json(&rom, &[&["--movie", movie.as_str()], extra].concat());
        assert!(output.status.success(), "{json}");
        let report = &json["movie"];
        assert_eq!(report["result"], "complete", "{report}");
        assert_eq!(report["matched"], 4);
        assert_eq!(report["core"]["same"], true);
        assert_eq!(report["core"]["recorded"], &lines[1][5..]);
        assert_eq!(json["requested_fields"], 4);
        assert_eq!(
            json["input"],
            serde_json::json!({"source": "movie", "movie_sha256": sha256_hex(text.as_bytes())})
        );
        assert!(json.get("verify_trace").is_none());
    }

    let edited = |name: &str, from: &str, to: &str| {
        assert!(text.contains(from), "{from}");
        scratch.file(name, text.replacen(from, to, 1).as_bytes())
    };
    // Another button in request 2 diverges there, on the state column.
    let changed = edited("changed.movie", "2 0x8000 -2 9", "2 0x4000 -2 9");
    let (output, json) = run_json(&rom, &["--movie", changed.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1), "{json}");
    assert_eq!(json["movie"]["result"], "diverged");
    assert_eq!(json["movie"]["divergence"]["request"], 2);
    assert_eq!(
        json["movie"]["divergence"]["columns"],
        serde_json::json!(["state"])
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("--movie: request 2 differs in state")
    );

    // A movie from another core build still verifies, and says so.
    let other_core = edited("core.movie", lines[1], &format!("core {}", "0".repeat(64)));
    let text_run = pinch64(&[
        "cartridge",
        "run",
        "--movie",
        other_core.to_str().unwrap(),
        rom.to_str().unwrap(),
    ]);
    assert!(text_run.status.success());
    let stdout = String::from_utf8(text_run.stdout).unwrap();
    assert!(
        stdout.contains(&format!("Movie core differs recorded {}", "0".repeat(64))),
        "{stdout}"
    );
    assert!(
        stdout.contains("Verify complete 4 of 4 requests matched"),
        "{stdout}"
    );

    // Other launch choices, media, rendering, request counts or a damaged
    // file are refused before the first request.
    let truncated = scratch.file("short.movie", &text.as_bytes()[..text.len() - 20]);
    let no_rows = edited("rows.movie", &format!("{}\n", rows[3]), "");
    let rendered = edited("render.movie", "render off", "render 1");
    let other_rom = edited("rom.movie", &sha256_hex(&rom_bytes), &"1".repeat(64));
    let header = edited("header.movie", "pinch64-movie 2", "pinch64-movie 9");
    let version_1 = edited("version-1.movie", "pinch64-movie 2", "pinch64-movie 1");
    let movie_arg = |movie: &Path| vec!["--movie".to_owned(), movie.to_str().unwrap().to_owned()];
    let original = PathBuf::from(&movie);
    for args in [
        movie_arg(&truncated),
        movie_arg(&no_rows),
        movie_arg(&rendered),
        movie_arg(&other_rom),
        movie_arg(&header),
        movie_arg(&version_1),
        [movie_arg(&original), vec!["--expansion-pak".to_owned()]].concat(),
        [movie_arg(&original), vec!["--rumble-pak".to_owned()]].concat(),
        [
            movie_arg(&original),
            vec!["--fields".to_owned(), "3".to_owned()],
        ]
        .concat(),
    ] {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        assert_startup_error(&rom, &args, "input");
    }

    // A recording never replaces a file, and needs a whole run.
    assert_startup_error(
        &rom,
        &["--fields", "4", "--movie-out", &movie],
        "output_paths",
    );
    let conflict = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "4",
        "--roundtrip-after",
        "2",
        "--movie-out",
        &path("restored.movie"),
        rom.to_str().unwrap(),
    ]);
    assert_eq!(conflict.status.code(), Some(2));
    assert!(!scratch.0.join("restored.movie").exists());
}

#[test]
fn compatibility_ipl3_publishes_the_console_words_on_both_engines() {
    // libdragon COMPAT writes osTvType at 0x300 and osVersion at 0x314.
    let scratch = Scratch::new("television");
    for (country, tv, version, name, clock, field_ticks) in [
        (b'E', 1, 1, "ntsc", 48_681_818, 1_567_040),
        (b'P', 0, 1, "pal", 49_656_530, 1_536_280),
        (b'B', 2, 5, "mpal", 48_628_316, 1_568_764),
    ] {
        let mut bytes = audio_image();
        bytes[0x3e] = country;
        let rom = scratch.file(&format!("{name}.z64"), &bytes);
        for engine in [&[][..], &["--fast"]] {
            let stem = format!("{name}-{}", engine.len());
            let memory = scratch.0.join(format!("{stem}.bin"));
            let movie = scratch.0.join(format!("{stem}.movie"));
            let options = [
                "--fields",
                "3",
                "--memory",
                "0x300:24",
                "--memory-out",
                memory.to_str().unwrap(),
                "--movie-out",
                movie.to_str().unwrap(),
            ];
            let (output, json) = run_json(&rom, &[engine, &options].concat());
            assert!(output.status.success(), "{json}");
            assert_eq!(json["audio"]["frames"], 64);
            let audio = json["fields"]
                .as_array()
                .unwrap()
                .iter()
                .find_map(|field| field["audio"].as_object())
                .unwrap();
            assert_eq!(audio["clock_hz"], clock);
            assert_eq!(audio["clocks_per_sample"], DACRATE + 1);
            // Same raster on each console: 262 lines of 3094 clocks and
            // one of 3093. The idle branch can retire across the boundary.
            let ticks = |i: usize| json["fields"][i]["ticks"].as_u64().unwrap();
            let interval = ticks(2) - ticks(1);
            assert!(
                interval.abs_diff(field_ticks) <= 2,
                "{name} {engine:?} {interval}"
            );
            let words = std::fs::read(memory).unwrap();
            assert_eq!(&words[..4], &[0, 0, 0, tv]);
            assert_eq!(&words[20..], &[0, 0, 0, version]);
            assert!(
                std::fs::read_to_string(&movie)
                    .unwrap()
                    .contains(&format!(" television {name} clock "))
            );
            let (output, json) = run_json(
                &rom,
                &[engine, &["--movie", movie.to_str().unwrap()]].concat(),
            );
            assert!(output.status.success(), "{json}");
            assert_eq!(json["movie"]["result"], "complete");
        }
    }
}

#[test]
fn a_movie_refuses_a_build_that_resolves_the_cartridge_differently() {
    let scratch = Scratch::new("movie-cartridge");
    // Libdragon's header extension declares a 4 Kbit EEPROM.
    let mut rom = image(&[video(), IDLE.to_vec()].concat(), &[]);
    rom[0x3c..0x40].copy_from_slice(b"EDE\x10");
    let rom = scratch.file("eeprom.z64", &rom);
    let save = scratch.file("eeprom.sav", &(0..512).map(|i| i as u8).collect::<Vec<_>>());
    let save = save.to_str().unwrap();
    let movie = scratch.0.join("eeprom.movie");
    let movie = movie.to_str().unwrap();
    let (output, json) = run_json(
        &rom,
        &["--fields", "2", "--save", save, "--movie-out", movie],
    );
    assert!(output.status.success(), "{json}");
    let text = std::fs::read_to_string(movie).unwrap();
    let build_line = "cartridge save eeprom-512 television ntsc clock no";
    assert_eq!(text.lines().nth(3), Some(build_line), "{text}");
    let out = scratch.0.join("out.sav");
    let out = out.to_str().unwrap();
    let (output, json) = run_json(&rom, &["--movie", movie, "--save", save, "--save-out", out]);
    assert!(output.status.success(), "{json}");
    assert_eq!(json["movie"]["result"], "complete");
    std::fs::remove_file(out).unwrap();

    // A build whose tables gave this image another save board, television
    // or clock would run another machine: refused before the first
    // request, and nothing is written.
    for (index, movie_line) in [
        "cartridge save eeprom-2048 television ntsc clock no",
        "cartridge save none television ntsc clock no",
        "cartridge save sram-32768 television ntsc clock no",
        "cartridge save eeprom-512 television pal clock no",
        "cartridge save eeprom-512 television mpal clock no",
        "cartridge save eeprom-512 television ntsc clock yes",
    ]
    .into_iter()
    .enumerate()
    {
        let edited = scratch.file(
            &format!("edited-{index}.movie"),
            text.replacen(build_line, movie_line, 1).as_bytes(),
        );
        let output = assert_startup_error(
            &rom,
            &[
                "--movie",
                edited.to_str().unwrap(),
                "--save",
                save,
                "--save-out",
                out,
            ],
            "input",
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(&format!("recorded where the core resolved this image as `{movie_line}`, but this build resolves `{build_line}`")),
            "{stderr}"
        );
        assert!(!Path::new(out).exists());
    }
    // The save a movie of another resolution was made with may not fit the
    // board this build resolves, which boot would refuse; the movie's reason
    // comes first.
    let large = scratch.file("large.sav", &[0; 2048]);
    let edited = scratch.file(
        "large.movie",
        text.replacen(
            build_line,
            "cartridge save eeprom-2048 television ntsc clock no",
            1,
        )
        .as_bytes(),
    );
    let output = assert_startup_error(
        &rom,
        &[
            "--movie",
            edited.to_str().unwrap(),
            "--save",
            large.to_str().unwrap(),
        ],
        "input",
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("as `cartridge save eeprom-2048"));
    // Without a movie, the same save is refused at boot.
    assert_startup_error(
        &rom,
        &["--fields", "1", "--save", large.to_str().unwrap()],
        "boot",
    );
}

#[test]
fn a_movie_records_pak_changes_where_they_took_effect() {
    let scratch = Scratch::new("movie-paks");
    // Poll once, then leave SI idle so the changes can apply.
    let code = [poll_four_ports(), video(), IDLE.to_vec()].concat();
    let rom = scratch.file("poll-once.z64", &image(&code, &poll_frame()));
    let card = scratch.file("card.pak", &vec![0x5a; 32 * 1024]);
    let other_card = scratch.file("other.pak", &vec![0xa5; 32 * 1024]);
    let card = card.to_str().unwrap();
    let movie = scratch.0.join("paks.movie");
    let movie = movie.to_str().unwrap();
    let planned = ["1:1=none", "2:3=rumble", "3:1=CARD"].map(|plan| plan.replace("CARD", card));
    let changes = |plans: &[String]| -> Vec<String> {
        plans
            .iter()
            .flat_map(|plan| ["--pak-change".to_owned(), plan.clone()])
            .collect()
    };
    let strs = |args: &[String]| args.iter().map(String::clone).collect::<Vec<_>>();
    let recording = [
        strs(&["--fields".into(), "6".into(), "--rumble-pak".into()]),
        changes(&planned),
        strs(&["--movie-out".into(), movie.into()]),
    ]
    .concat();
    let args: Vec<&str> = recording.iter().map(String::as_str).collect();
    let (output, json) = run_json(&rom, &args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["movie_out"]["written"], true, "{json}");

    // Each change is recorded at the request where it took effect. That is
    // later than planned when the guest's serial work is in flight; here it
    // is not, so the requests match the plan.
    let made = json["pak_changes"].as_array().unwrap();
    assert_eq!(made.len(), 3);
    let card_sha = sha256_hex(&vec![0x5a; 32 * 1024]);
    // The plan: remove port 1's Rumble Pak at 1, insert a Rumble Pak in
    // port 3 at 2 and the card in port 1 at 3.
    let expected: Vec<(u64, u64, String)> = vec![
        (1, 1, "none".to_owned()),
        (2, 3, "rumble".to_owned()),
        (3, 1, format!("controller {card_sha}")),
    ];
    let mut reported: Vec<(u64, u64, String)> = made
        .iter()
        .map(|change| {
            assert_eq!(change["outcome"], "done", "{change}");
            let slot = match change["change"].as_str().unwrap() {
                "controller" => format!("controller {card_sha}"),
                other => other.to_owned(),
            };
            (
                change["request"].as_u64().unwrap(),
                change["port"].as_u64().unwrap(),
                slot,
            )
        })
        .collect();
    reported.sort();
    assert_eq!(reported, expected);
    let text = std::fs::read_to_string(movie).unwrap();
    let lines: Vec<String> = expected
        .iter()
        .map(|(request, port, slot)| format!("pak {request} {port} {slot}"))
        .collect();
    assert!(
        text.contains(&format!("\nend 6\n{}\ntrace\n", lines.join("\n"))),
        "{text}"
    );

    // Replaying needs one --pak-change per `pak` line, at its request.
    let at_made: Vec<String> = expected
        .iter()
        .map(|(request, port, slot)| {
            let target = if slot.starts_with("controller") {
                card
            } else {
                slot.as_str()
            };
            format!("{request}:{port}={target}")
        })
        .collect();
    let verify = |plans: &[String]| {
        let args = [
            strs(&["--movie".into(), movie.into(), "--rumble-pak".into()]),
            changes(plans),
        ]
        .concat();
        let args: Vec<String> = args;
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        run_json(&rom, &args)
    };
    let (output, json) = verify(&at_made);
    assert!(output.status.success(), "{json}");
    assert_eq!(json["movie"]["result"], "complete", "{json}");
    assert_eq!(json["movie"]["matched"], 6);

    // Missing, moved or different changes are refused before boot.
    let moved = at_made[0].replacen(
        &format!("{}:", expected[0].0),
        &format!("{}:", expected[0].0 + 1),
        1,
    );
    let other = at_made
        .iter()
        .map(|plan| plan.replace(card, other_card.to_str().unwrap()))
        .collect::<Vec<_>>();
    let extra = [at_made.clone(), vec!["4:2=rumble".to_owned()]].concat();
    for plans in [
        at_made[..2].to_vec(),
        [vec![moved], at_made[1..].to_vec()].concat(),
        other,
        extra,
    ] {
        let (output, json) = verify(&plans);
        assert_eq!(output.status.code(), Some(1), "{json}");
        assert_eq!(json["stage"], "input", "{json}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("the movie's Pak changes are"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    // A movie without Pak changes refuses one too.
    let plain = scratch.0.join("plain.movie");
    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "6",
            "--rumble-pak",
            "--movie-out",
            plain.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{json}");
    assert!(!std::fs::read_to_string(&plain).unwrap().contains("\npak "));
    let (output, json) = run_json(
        &rom,
        &[
            "--movie",
            plain.to_str().unwrap(),
            "--rumble-pak",
            "--pak-change",
            "1:1=none",
        ],
    );
    assert_eq!(json["stage"], "input", "{json}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("the movie's Pak changes are none"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    // Removing a missing Pak leaves every digest unchanged. The event
    // itself must still match, and stop the replay at the first failure.
    let empty = std::fs::read_to_string(&plain)
        .unwrap()
        .replace("\ntrace\n", "\npak 1 2 none\ntrace\n");
    std::fs::write(&plain, &empty).unwrap();
    let (output, json) = run_json(
        &rom,
        &[
            "--movie",
            plain.to_str().unwrap(),
            "--rumble-pak",
            "--pak-change",
            "1:2=none",
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{json}");
    assert_eq!(json["movie"]["result"], "diverged");
    assert_eq!(json["movie"]["matched"], 1);
    assert_eq!(json["movie"]["divergence"]["request"], 1);
    assert_eq!(
        json["movie"]["divergence"]["columns"],
        serde_json::json!(["pak"])
    );
    assert_eq!(json["fields"].as_array().unwrap().len(), 2);

    // Report both outcomes if the recording also claims a halt at
    // that same boundary.
    let both = empty.replace("pak 1 2 none", "pak 5 2 none\nhalt unsupported_address");
    std::fs::write(&plain, both).unwrap();
    let (output, json) = run_json(
        &rom,
        &[
            "--movie",
            plain.to_str().unwrap(),
            "--rumble-pak",
            "--pak-change",
            "5:2=none",
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{json}");
    assert_eq!(json["movie"]["divergence"]["request"], 5);
    assert_eq!(
        json["movie"]["divergence"]["columns"],
        serde_json::json!(["pak", "halt"])
    );

    // A refused change leaves no movie: port 2 has no Pak to remove.
    let refused = scratch.0.join("refused.movie");
    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "3",
            "--pak-change",
            "1:2=none",
            "--movie-out",
            refused.to_str().unwrap(),
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{json}");
    assert_eq!(json["movie_out"]["written"], false);
    assert!(!refused.exists());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("was not made (outcome empty)"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// PIF frames for a Voice Recognition Unit in port 4, as ultralib's
/// `src/voice` builds them: three skipped channels, a padding byte, the
/// packet at address 0 (codeword 0), the end marker and the configure bit.
fn voice_frames() -> Vec<u32> {
    let write4 = |data: [u8; 4]| [vec![0xff, 7, 1, 0x0c, 0, 0], data.to_vec(), vec![0xff]].concat();
    let read36 = [vec![0xff, 3, 37, 0x09, 0, 0], vec![0xff; 37]].concat();
    // One dictionary word as osVoiceSetWord writes it: leading zeros, the
    // marker 3, a zero halfword, the word's Shift JIS characters あ and い
    // as little-endian halfwords, and a closing zero halfword.
    let mut word = vec![0xff, 23, 1, 0x0a, 0, 0];
    word.extend([0; 10]);
    word.extend([3, 0, 0, 0, 0xa0, 0x82, 0xa2, 0x82, 0, 0]);
    word.push(0xff);
    let read2 = [vec![0xff, 3, 3, 0x0b, 0, 0], vec![0xff; 3]].concat();
    // Init, room for one word, the word, the status read that loads it,
    // then the loop: result, read the 36 result bytes, start again.
    let packets = [
        write4([0, 0, 1, 0]),
        write4([2, 0, 1, 0]),
        word,
        read2,
        write4([0, 0, 6, 0]),
        read36,
        write4([5, 0, 0, 0]),
    ];
    let mut bytes = Vec::new();
    for packet in packets {
        let mut frame = vec![0; 3];
        frame.extend(packet);
        frame.push(0xfe);
        frame.resize(64, 0);
        frame[63] = 1;
        bytes.extend(frame);
    }
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(u32::from_be_bytes)
        .collect()
}

/// Initialize the unit and load one word, then ask it for a result, read
/// it, start recognition again and wait, over and over.
fn voice_image() -> Vec<u8> {
    const REPLY: u32 = PAYLOAD_END;
    // The seven frames end at the payload's end, the last four at RDP_LIST.
    const FRAMES: u32 = RDP_LIST - 3 * 64;
    let frame = |index: u32| FRAMES + 64 * index;
    let mut code = Vec::new();
    for index in 0..4 {
        code.extend(joybus_exchange(frame(index), REPLY));
    }
    code.extend(video());
    let top = code.len();
    for index in 4..7 {
        code.extend(joybus_exchange(frame(index), REPLY));
    }
    // Listen for most of each lap, so that utterances find the unit
    // listening at most request boundaries.
    code.extend([
        0x340b_8000, // t3 = 0x8000
        0x256b_ffff, // t3 -= 1
        0x1560_fffe, // until zero
        0,
    ]);
    let back = top as i32 - code.len() as i32 - 1;
    code.extend([0x1000_0000 | (back as u32 & 0xffff), 0]);
    assert!(SEGMENT + 4 * code.len() as u32 <= FRAMES);
    code.resize(((FRAMES - SEGMENT) / 4) as usize, 0);
    let frames = voice_frames();
    let (first, list) = frames.split_at(3 * 16);
    code.extend(first);
    image(&code, list)
}

#[test]
fn a_movie_records_utterances_and_says_them_again() {
    let scratch = Scratch::new("movie-voice");
    let rom = scratch.file("voice.z64", &voice_image());
    let path = |name: &str| scratch.0.join(name).to_str().unwrap().to_owned();
    let movie = path("voice.movie");
    let stderr = |output: &Output| String::from_utf8_lossy(&output.stderr).into_owned();
    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "8",
            "--voice-unit",
            "4",
            "--say",
            "2=none",
            "--say",
            "2=none",
            "--movie-out",
            &movie,
        ],
    );
    assert!(output.status.success(), "{json} {}", stderr(&output));
    assert_eq!(
        json["voice_unit"]["dictionary"],
        serde_json::json!(["82a082a2"])
    );
    assert_eq!(json["voice_unit"]["names"], serde_json::json!(["あい"]));
    let said = &json["voice_unit"]["said"];
    assert_eq!(said[0]["outcome"], "answered", "{json}");
    let request = said[0]["request"].as_u64().unwrap();
    assert!((2..8).contains(&request), "{json}");
    // The second waits until the game has read the first.
    assert_eq!(said[1]["outcome"], "answered", "{json}");
    let second = said[1]["request"].as_u64().unwrap();
    assert!((request + 1..8).contains(&second), "{json}");
    let text = std::fs::read_to_string(&movie).unwrap();
    assert!(
        text.contains(&format!(
            "\nend 8\nvoice-unit 4\nsay {request} none\nsay {second} none\ntrace\n"
        )),
        "{text}"
    );

    // The movie plugs in the unit and says each word at its request.
    let (output, json) = run_json(&rom, &["--movie", &movie]);
    assert!(output.status.success(), "{json} {}", stderr(&output));
    assert_eq!(json["movie"]["result"], "complete", "{json}");
    for (said, at) in json["voice_unit"]["said"]
        .as_array()
        .unwrap()
        .iter()
        .zip([request, second])
    {
        assert_eq!(said["request"], at, "{json}");
        assert_eq!(said["planned"], at, "{json}");
        assert_eq!(said["outcome"], "answered", "{json}");
    }
    assert_eq!(json["voice_unit"]["said"].as_array().unwrap().len(), 2);

    // Without the utterance, or without the unit, the run differs.
    let edit = |name: &str, from: &str, to: &str| {
        let edited = path(name);
        assert!(text.contains(from));
        std::fs::write(&edited, text.replacen(from, to, 1)).unwrap();
        edited
    };
    // The unit's state is part of each row, so the run without the unit
    // differs at once and the one without the utterance where it was said.
    for (edited, differs) in [
        (
            edit("unsaid.movie", &format!("say {request} none\n"), ""),
            request,
        ),
        (
            edit(
                "no-unit.movie",
                &format!("voice-unit 4\nsay {request} none\nsay {second} none\n"),
                "",
            ),
            0,
        ),
    ] {
        let (output, json) = run_json(&rom, &["--movie", &edited]);
        assert_eq!(output.status.code(), Some(1), "{json}");
        assert_eq!(json["movie"]["result"], "diverged", "{json}");
        assert_eq!(json["movie"]["divergence"]["request"], differs, "{json}");
    }
    // The run without the first utterance stops there, before the second.
    let (output, _) = run_json(&rom, &["--movie", &path("unsaid.movie")]);
    assert!(
        stderr(&output).contains(&format!(
            "--movie `say {second} none`: not reached before the run ended"
        )),
        "{}",
        stderr(&output)
    );

    // Before the first field the unit is not listening, so it refuses.
    let early = edit("early.movie", &format!("say {request} none"), "say 0 none");
    let (output, json) = run_json(&rom, &["--movie", &early]);
    assert_eq!(json["movie"]["divergence"]["request"], 0);
    assert!(
        json["movie"]["divergence"]["columns"]
            .as_array()
            .unwrap()
            .iter()
            .any(|column| column == "voice")
    );
    assert_eq!(output.status.code(), Some(1), "{json}");
    assert!(
        stderr(&output).contains("--movie `say 0 none`: the unit refused it before request 0"),
        "{}",
        stderr(&output)
    );

    // The movie's unit replaces the options.
    let output = pinch64(&[
        "cartridge",
        "run",
        "--movie",
        &movie,
        "--voice-unit",
        "4",
        rom.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("cannot be used with"),
        "{}",
        stderr(&output)
    );

    // A word the dictionary lacks is never said, so no movie is written.
    let unsaid = path("word.movie");
    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "4",
            "--voice-unit",
            "4",
            "--say",
            "1=1",
            "--movie-out",
            &unsaid,
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{json}");
    assert_eq!(json["movie_out"]["written"], false, "{json}");
    assert!(!Path::new(&unsaid).exists());
    assert!(
        stderr(&output)
            .contains("--movie-out: an utterance planned by --say was not said or not read"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn an_input_script_drives_controllers_per_field() {
    let scratch = Scratch::new("input");
    let rom_bytes = controller_image();
    let rom = scratch.file("poll.z64", &rom_bytes);
    // Start on port 1 from field 0, port 3 from field 1, then A on port 1
    // with the stick at (-2, 9) from field 2. The comment and identity lines
    // follow the desktop's format.
    let script = format!(
        "# scripted presses\nprogram {}\nstart boot\n0 0x1000 0 0\n1 port 3 0x8000 5 -7\n2 0x8000 -2 9\nend 3\n",
        sha256_hex(&rom_bytes)
    );
    let input = scratch.file("poll.script", script.as_bytes());
    let range = format!("{REPLY:#x}:28");
    let args = [
        "--fields",
        "3",
        "--memory",
        &range,
        "--input",
        input.to_str().unwrap(),
        "--input-digest",
        "--replay-trace",
        "--controller-polls",
    ];
    let (output, json) = run_json(&rom, &args);
    assert!(output.status.success(), "{json}");
    // The reply bytes the last poll leaves: the TX/RX header and command, then
    // buttons and the signed stick bytes; an empty port sets RX bit 7 (No
    // Device) and leaves its buffer as the frame wrote it.
    let expected: [u8; 28] = [
        1, 4, 1, 0x80, 0, 0xfe, 9, // port 1: A, (-2, 9)
        1, 0x84, 1, 0, 0, 0, 0, // port 2: empty
        1, 4, 1, 0x80, 0, 5, 0xf9, // port 3: A, (5, -7)
        1, 0x84, 1, 0, 0, 0, 0, // port 4: empty
    ];
    assert_eq!(
        json["memory"][0]["sha256"],
        sha256_hex(&expected).as_str(),
        "{json}"
    );

    // Only port 1 is connected in the first field. After restore port 3
    // connects, then port 1's buttons and stick change.
    let (output, mut restored) = run_json(
        &rom,
        &[args.as_slice(), &["--roundtrip-after", "1"]].concat(),
    );
    assert!(output.status.success(), "{restored}");
    assert!(json.get("roundtrip").is_none());
    assert_restored_roundtrip(&mut restored, 1);
    assert_eq!(restored, json);

    // Earlier requests see the state held during their own field: Start on
    // port 1 with port 3 connected in field 1, and port 3 still empty in field 0.
    let mut field_1 = expected;
    field_1[3..7].copy_from_slice(&[0x10, 0, 0, 0]);
    let mut field_0 = field_1;
    field_0[14..21].copy_from_slice(&[1, 0x84, 1, 0, 0, 0, 0]);
    for (fields, reply) in [("2", field_1), ("1", field_0)] {
        let (output, json) = run_json(
            &rom,
            &[
                "--fields",
                fields,
                "--memory",
                &range,
                "--input",
                input.to_str().unwrap(),
            ],
        );
        assert!(output.status.success(), "{json}");
        assert_eq!(
            json["memory"][0]["sha256"],
            sha256_hex(&reply).as_str(),
            "{fields}: {json}"
        );
    }

    // No Device differs from a neutral read even when the reply buffer is zero.
    std::fs::write(&input, "0 none\n0 port 3 0x8000 5 -7\n1 0x0000 0 0\n").unwrap();
    let mut primary = expected;
    primary[3..7].fill(0);
    for (fields, rx) in [("1", 0x84), ("2", 4)] {
        primary[1] = rx;
        let mut replay = args;
        replay[1] = fields;
        let (output, json) = run_json(&rom, &replay);
        assert!(output.status.success(), "{json}");
        assert_eq!(json["memory"][0]["sha256"], sha256_hex(&primary).as_str());
    }

    // Without a script every port but the first is empty and nothing is held.
    let (output, json) = run_json(&rom, &["--fields", "1", "--memory", &range]);
    assert!(output.status.success(), "{json}");
    let mut idle = expected;
    idle[3..7].fill(0);
    idle[14..21].copy_from_slice(&[1, 0x84, 1, 0, 0, 0, 0]);
    assert_eq!(
        json["memory"][0]["sha256"],
        sha256_hex(&idle).as_str(),
        "{json}"
    );
}

#[test]
fn expanded_recording_replays_on_the_matching_console() {
    let scratch = Scratch::new("expanded-script");
    let image = controller_image();
    let rom = scratch.file("expanded.z64", &image);
    let text = format!(
        "program {}\nstart boot expansion-pak\n0 0x8000 0 0\nend 2\n",
        sha256_hex(&image)
    );
    let input = scratch.file("expanded.script", text.as_bytes());
    let (output, report) = run_json(
        &rom,
        &[
            "--expansion-pak",
            "--fields",
            "2",
            "--input",
            input.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{report}");
    assert_eq!(report["expansion_pak"], true);
    assert_eq!(report["fields"].as_array().unwrap().len(), 2);
    assert!(report["halt"].is_null());
}

#[test]
fn an_input_script_for_another_run_is_refused() {
    let scratch = Scratch::new("input-refused");
    let rom = scratch.file("poll.z64", &controller_image());
    let other = format!("program {}\n0 0x1000 0 0\n", "0".repeat(64));
    for (script, fields, hardware, message) in [
        (other.as_str(), "1", None, "is for program 0000"),
        (
            "start fresh\n0 0x1000 0 0\n",
            "1",
            None,
            "declares `start fresh`",
        ),
        ("0 0x1000 0 0\nend 2\n", "3", None, "ends before field 2"),
        ("0 nonsense\n", "1", None, "expected `FIELD 0xBUTTONS X Y`"),
        // Legacy boots select 4 MiB. Check the reverse mismatch too.
        (
            "start boot\n0 0x1000 0 0\n",
            "1",
            Some("--expansion-pak"),
            "declares `start boot`",
        ),
        (
            "start boot expansion-pak\n0 0x1000 0 0\n",
            "1",
            None,
            "declares `start boot expansion-pak`",
        ),
        (
            "start boot\n0 0x1000 0 0\n",
            "1",
            Some("--is-viewer"),
            "without IS-Viewer",
        ),
    ] {
        let input = scratch.file("poll.script", script.as_bytes());
        let mut arguments = vec!["cartridge", "run", "--fields", fields];
        arguments.extend(hardware);
        arguments.extend(["--input", input.to_str().unwrap(), rom.to_str().unwrap()]);
        let output = pinch64(&arguments);
        assert!(!output.status.success(), "{script}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(message), "{script}: {stderr}");
        assert!(output.stdout.is_empty(), "{script}");
    }
}

const PAK_BYTES: usize = 32_768;
const PAK_STATUS_FRAME: u32 = 0xc00;
const PAK_REPLIES: u32 = PAK_STATUS_FRAME + 64;

/// Joybus frame for one Pak command. Leading zero bytes skip idle ports.
fn pak_frame(port: usize, command: &[u8], reply_len: usize) -> [u8; 64] {
    let mut frame = [0; 64];
    let start = port - 1;
    frame[start..start + 2].copy_from_slice(&[command.len() as u8, reply_len as u8]);
    let payload = start + 2;
    frame[payload..payload + command.len()].copy_from_slice(command);
    frame[payload + command.len() + reply_len] = 0xfe;
    frame[63] = 1;
    frame
}

fn assert_startup_error(rom: &Path, args: &[&str], stage: &str) -> Output {
    let (output, report) = run_json(rom, args);
    assert_eq!(output.status.code(), Some(1), "{report}");
    assert_eq!(
        report,
        serde_json::json!({
            "format": "pinch64-cartridge-startup",
            "version": 1,
            "outcome": "error",
            "stage": stage,
            "requests_attempted": 0,
        }),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn mixed_pak_image() -> Vec<u8> {
    // Command 0x02 reads 32 bytes and its CRC at block 0 (address CRC 0).
    // Command 0x03 writes 32 bytes; the Rumble Pak's motor is at 0xc000
    // (address CRC 0x1b, as used by libultra osMotorStart).
    let read = [0x02, 0, 0];
    let mut write = [0x5a; 35];
    write[..3].copy_from_slice(&[0x03, 0, 0]);
    let mut motor = [1; 35];
    motor[..3].copy_from_slice(&[0x03, 0xc0, 0x1b]);
    let frames = [
        pak_frame(1, &read, 33),
        pak_frame(3, &read, 33),
        pak_frame(3, &write, 1),
        pak_frame(2, &motor, 1),
    ];
    // Query status on all four ports before the Pak commands so each
    // accessory can finish reporting its insertion.
    let mut code = vec![0x3c08_a000]; // t0 = uncached RDRAM
    for (offset, word) in [
        (0, 0x0103_0000),
        (4, 0x0000_0103),
        (8, 0x0000_0000),
        (12, 0x0103_0000),
        (16, 0x0000_0103),
        (20, 0x0000_0000),
        (24, 0xfe00_0000),
        (60, 1),
    ] {
        code.extend(store(PAK_STATUS_FRAME + offset, word));
    }
    code.extend(joybus_exchange(PAK_STATUS_FRAME, PAK_REPLIES));
    for offset in [0, 64, 128, 192] {
        code.extend(joybus_exchange(RDP_LIST + offset, PAK_REPLIES + offset));
    }
    code.extend(video());
    code.extend(IDLE);
    let words: Vec<u32> = frames
        .as_flattened()
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(u32::from_be_bytes)
        .collect();
    image(&code, &words)
}

#[test]
fn a_mixed_pak_replay_uses_the_recorded_ports_and_bytes() {
    let scratch = Scratch::new("pak-replay");
    let mut primary = vec![0x49; PAK_BYTES];
    let marker = b"private-primary-card-contents";
    primary[..marker.len()].copy_from_slice(marker);
    let third = vec![0x83; PAK_BYTES];
    let primary_file = scratch.file("private-primary.pak", &primary);
    let third_file = scratch.file("private-third.pak", &third);
    let third_arg = format!("3={}", third_file.display());
    let rom_bytes = mixed_pak_image();
    let rom = scratch.file("paks.z64", &rom_bytes);
    let primary_sha = sha256_hex(&primary);
    let third_sha = sha256_hex(&third);
    let script = format!(
        "program {}\nstart boot pak {primary_sha} port 2 rumble port 3 pak {third_sha} port 4 rumble\n\
         0 0x0000 0 0\n0 port 2 0x0000 0 0\n0 port 3 0x0000 0 0\n0 port 4 0x0000 0 0\nend 1\n",
        sha256_hex(&rom_bytes)
    );
    let input = scratch.file("paks.script", script.as_bytes());
    let primary_reply = format!("{:#x}:32", PAK_REPLIES + 5);
    let third_reply = format!("{:#x}:32", PAK_REPLIES + 64 + 7);
    let base = [
        "--fields",
        "1",
        "--input",
        input.to_str().unwrap(),
        "--controller-pak",
        primary_file.to_str().unwrap(),
        "--port-rumble-pak",
        "4",
        "--port-rumble-pak",
        "2",
    ];
    let (output, report) = run_json(
        &rom,
        &[
            base.as_slice(),
            &[
                "--port-controller-pak",
                &third_arg,
                "--memory",
                &primary_reply,
                "--memory",
                &third_reply,
            ],
        ]
        .concat(),
    );
    assert!(output.status.success(), "{report}");
    assert_eq!(report["fields"][0]["outcome"], "field");
    assert_eq!(
        report["memory"][0]["sha256"],
        sha256_hex(&primary[..32]).as_str()
    );
    assert_eq!(
        report["memory"][1]["sha256"],
        sha256_hex(&third[..32]).as_str()
    );
    let mut final_third = third.clone();
    final_third[..32].fill(0x5a);
    assert_eq!(
        report["paks"],
        serde_json::json!([
            {"kind": "controller", "initial_sha256": primary_sha, "final_sha256": primary_sha, "changed": false},
            {"kind": "rumble", "motor_on": true, "on_requests": 1, "first_on": 1, "last_on": 1},
            {"kind": "controller", "initial_sha256": third_sha, "final_sha256": sha256_hex(&final_third), "changed": true},
            {"kind": "rumble", "motor_on": false, "on_requests": 0, "first_on": null, "last_on": null},
        ])
    );
    let json = String::from_utf8(output.stdout).unwrap();
    for private in [
        scratch.0.to_str().unwrap(),
        "private-primary.pak",
        "private-third.pak",
        std::str::from_utf8(marker).unwrap(),
    ] {
        assert!(!json.contains(private), "{json}");
    }

    // Omitting the third Pak or giving it other bytes fails script validation.
    let wrong = scratch.file("wrong.pak", &primary);
    let wrong_arg = format!("3={}", wrong.display());
    for extra in [vec![], vec!["--port-controller-pak", &wrong_arg]] {
        let args = [base.as_slice(), &extra].concat();
        let error = assert_startup_error(&rom, &args, "input");
        let stderr = String::from_utf8_lossy(&error.stderr);
        assert!(stderr.contains("declares `start boot pak"), "{stderr}");
    }
    assert_eq!(std::fs::read(primary_file).unwrap(), primary);
    assert_eq!(std::fs::read(third_file).unwrap(), third);
    assert_eq!(std::fs::read(wrong).unwrap(), primary);
}

#[test]
fn an_explicit_empty_primary_slot_does_not_empty_other_ports() {
    let scratch = Scratch::new("empty-primary");
    let rom = scratch.file("idle.z64", &image(&[video(), IDLE.to_vec()].concat(), &[]));
    let (output, report) = run_json(
        &rom,
        &["--fields", "1", "--no-pak", "--port-rumble-pak", "2"],
    );
    assert!(output.status.success(), "{report}");
    assert!(report["paks"][0].is_null());
    assert_eq!(report["paks"][1]["kind"], "rumble");
    let (output, _) = run_json(
        &rom,
        &["--fields", "1", "--no-pak", "--transfer-pak", "1=none"],
    );
    assert!(!output.status.success());
}

#[test]
fn a_primary_rumble_recording_reports_only_its_own_pak() {
    let scratch = Scratch::new("primary-rumble-replay");
    let rom = scratch.file(
        "rumble.z64",
        &image(&[video(), IDLE.to_vec()].concat(), &[]),
    );
    let input = scratch.file("rumble.script", b"start boot rumble\nend 1\n");
    let (output, report) = run_json(
        &rom,
        &[
            "--fields",
            "1",
            "--rumble-pak",
            "--input",
            input.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{report}");
    assert_eq!(
        report["paks"],
        serde_json::json!([
            {"kind": "rumble", "motor_on": false, "on_requests": 0, "first_on": null, "last_on": null},
            null,
            null,
            null
        ])
    );
}

#[test]
fn pak_inputs_require_existing_raw_files_and_one_pak_per_port() {
    let scratch = Scratch::new("refused-paks");
    let rom = scratch.file("poll.z64", &controller_image());
    let missing = scratch.0.join("missing.pak");
    let short = scratch.file("short.pak", &vec![0x75; PAK_BYTES - 1]);
    let long = scratch.file("long.pak", &vec![0x47; PAK_BYTES + 1]);
    for path in [&missing, &short, &long] {
        let output = assert_startup_error(
            &rom,
            &["--fields", "1", "--controller-pak", path.to_str().unwrap()],
            "read_pak",
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(path.to_str().unwrap()), "{stderr}");
    }
    assert!(!missing.exists());
    assert_eq!(std::fs::read(short).unwrap(), vec![0x75; PAK_BYTES - 1]);
    assert_eq!(std::fs::read(long).unwrap(), vec![0x47; PAK_BYTES + 1]);

    let card = scratch.file("valid.pak", &vec![0; PAK_BYTES]);
    let port = format!("3={}", card.display());
    assert_startup_error(
        &rom,
        &[
            "--fields",
            "1",
            "--port-controller-pak",
            &port,
            "--port-rumble-pak",
            "3",
        ],
        "read_pak",
    );
}

#[test]
fn cartridge_outputs_cannot_alias_read_only_pak_files() {
    let scratch = Scratch::new("pak-output-alias");
    let rom = scratch.file("counter.z64", &sram_counter_image());
    let contents = vec![0x68; PAK_BYTES];
    let card = scratch.file("private.pak", &contents);
    let export = scratch.0.join("export.sav");
    std::fs::hard_link(&card, &export).unwrap();
    let port = format!("4={}", card.display());
    let linked_pak_out = format!("4={}", export.display());
    let other = scratch.0.join("absent.pak");
    let primary_out = format!("1={}", other.display());
    let extra_out = format!("4={}", other.display());
    let base = ["--fields", "1", "--port-controller-pak", &port];
    for extra in [
        vec!["--save-out", export.to_str().unwrap()],
        vec!["--render", "--scanout", card.to_str().unwrap()],
        vec!["--pak-out", &linked_pak_out],
        vec![
            "--pak-out",
            &extra_out,
            "--save-out",
            other.to_str().unwrap(),
        ],
        vec![
            "--controller-pak",
            card.to_str().unwrap(),
            "--pak-out",
            &primary_out,
            "--pak-out",
            &extra_out,
        ],
    ] {
        let args = [base.as_slice(), &extra].concat();
        assert_startup_error(&rom, &args, "output_paths");
        assert!(!other.exists());
    }
    assert_eq!(std::fs::read(card).unwrap(), contents);
    assert_eq!(std::fs::read(export).unwrap(), contents);
}

#[test]
fn pak_exports_follow_the_requested_ports_and_boot_again() {
    let scratch = Scratch::new("pak-exports");
    let rom = scratch.file("paks.z64", &mixed_pak_image());
    let primary = vec![0x49; PAK_BYTES];
    let third = vec![0x83; PAK_BYTES];
    let fourth = vec![0x24; PAK_BYTES];
    let primary_file = scratch.file("primary.pak", &primary);
    let third_file = scratch.file("third.pak", &third);
    let fourth_file = scratch.file("fourth.pak", &fourth);
    let third_arg = format!("3={}", third_file.display());
    let fourth_arg = format!("4={}", fourth_file.display());
    let third_export = scratch.0.join("third-export.pak");
    let fourth_export = scratch.0.join("fourth-export.pak");
    let third_out = format!("3={}", third_export.display());
    let fourth_out = format!("4={}", fourth_export.display());
    // The guest writes port 3's card. Port 4 stays disconnected throughout.
    let input = scratch.file("connect.script", b"0 port 3 0x0000 0 0\nend 1\n");
    let base = ["--fields", "1", "--input", input.to_str().unwrap()];
    let (output, report) = run_json(
        &rom,
        &[
            base.as_slice(),
            &[
                "--controller-pak",
                primary_file.to_str().unwrap(),
                "--port-controller-pak",
                &third_arg,
                "--port-controller-pak",
                &fourth_arg,
                "--pak-out",
                &fourth_out,
                "--pak-out",
                &third_out,
            ],
        ]
        .concat(),
    );
    assert!(output.status.success(), "{report}");
    assert_eq!(report["paks"][0]["kind"], "controller");
    assert!(report["paks"][0].get("written").is_none());
    assert!(report["paks"][1].is_null());
    assert_eq!(report["paks"][2]["written"], true);
    assert_eq!(report["paks"][2]["changed"], true);
    assert_eq!(report["paks"][3]["written"], true);
    assert_eq!(report["paks"][3]["changed"], false);
    let mut exported_third = third.clone();
    exported_third[..32].fill(0x5a);
    assert_eq!(
        report["paks"][2]["final_sha256"],
        sha256_hex(&exported_third).as_str()
    );
    assert_eq!(std::fs::read(&third_export).unwrap(), exported_third);
    assert_eq!(std::fs::read(&fourth_export).unwrap(), fourth);

    let reply = format!("{:#x}:32", PAK_REPLIES + 64 + 7);
    let (output, report) = run_json(
        &rom,
        &[
            base.as_slice(),
            &["--port-controller-pak", &third_out, "--memory", &reply],
        ]
        .concat(),
    );
    assert!(output.status.success(), "{report}");
    assert_eq!(
        report["paks"][2]["initial_sha256"],
        sha256_hex(&exported_third).as_str()
    );
    assert_eq!(
        report["memory"][0]["sha256"],
        sha256_hex(&[0x5a; 32]).as_str()
    );
    assert!(report["paks"][2].get("written").is_none());
    assert_eq!(std::fs::read(third_export).unwrap(), exported_third);
    assert_eq!(std::fs::read(primary_file).unwrap(), primary);
    assert_eq!(std::fs::read(third_file).unwrap(), third);
    assert_eq!(std::fs::read(fourth_file).unwrap(), fourth);
}

#[test]
fn an_existing_unrelated_file_refuses_a_pak_export_after_the_run() {
    let scratch = Scratch::new("pak-export-no-clobber");
    let rom = scratch.file("poll.z64", &controller_image());
    let contents = vec![0x34; PAK_BYTES];
    let card = scratch.file("source.pak", &contents);
    let existing = scratch.file("private-export.pak", b"keep this file");
    let destination = format!("1={}", existing.display());
    let (output, report) = run_json(
        &rom,
        &[
            "--fields",
            "1",
            "--controller-pak",
            card.to_str().unwrap(),
            "--pak-out",
            &destination,
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{report}");
    assert_eq!(report["fields"][0]["outcome"], "field");
    assert_eq!(report["paks"][0]["written"], false);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(&format!("--pak-out {destination}")),
        "{stderr}"
    );
    assert!(
        !String::from_utf8(output.stdout)
            .unwrap()
            .contains("private-export.pak")
    );
    assert_eq!(std::fs::read(existing).unwrap(), b"keep this file");
    assert_eq!(std::fs::read(card).unwrap(), contents);
}

#[test]
fn pak_export_requests_need_one_controller_pak_per_requested_port() {
    let scratch = Scratch::new("invalid-pak-export");
    let rom = scratch.file("poll.z64", &controller_image());
    let contents = vec![0x34; PAK_BYTES];
    let card = scratch.file("source.pak", &contents);
    let first = scratch.0.join("first.pak");
    let second = scratch.0.join("second.pak");
    let first_out = format!("1={}", first.display());
    let duplicate_out = format!("1={}", second.display());
    let extra_out = format!("4={}", second.display());
    let base = [
        "--fields",
        "1",
        "--controller-pak",
        card.to_str().unwrap(),
        "--pak-out",
        &first_out,
    ];
    for extra in [
        vec!["--pak-out", &duplicate_out],
        vec!["--pak-out", &extra_out],
        vec!["--port-rumble-pak", "4", "--pak-out", &extra_out],
    ] {
        let args = [base.as_slice(), &extra].concat();
        assert_startup_error(&rom, &args, "read_pak");
        assert!(!first.exists());
        assert!(!second.exists());
    }
    assert_eq!(std::fs::read(card).unwrap(), contents);
}

#[test]
fn export_refuses_a_hard_link_to_the_input_save() {
    let scratch = Scratch::new("export-hardlink");
    let rom = scratch.file("counter.z64", &sram_counter_image());
    let save = scratch.file("input.sav", &sram_with(7));
    let export = scratch.0.join("export.sav");
    std::fs::hard_link(&save, &export).unwrap();
    let output = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "2",
        "--save",
        save.to_str().unwrap(),
        "--save-out",
        export.to_str().unwrap(),
        rom.to_str().unwrap(),
    ]);
    assert!(
        std::fs::read(&save).unwrap() == sram_with(7),
        "export changed its input"
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--save and --save-out both name"));
}

/// A guest that reads the cartridge clock's time block through the PIF and
/// leaves the reply at `CLOCK_REPLY`, with an ED header that declares the
/// clock and no save.
fn clock_image() -> Vec<u8> {
    let mut frame = [0; 64];
    frame[4..8].copy_from_slice(&[2, 9, 7, 2]); // read block 2
    frame[17] = 0xfe;
    frame[63] = 1;
    let frame: Vec<u32> = frame
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(u32::from_be_bytes)
        .collect();
    let mut code = joybus_exchange(RDP_LIST, CLOCK_REPLY);
    code.extend(video());
    code.extend(IDLE);
    let mut rom = image(&code, &frame);
    rom[0x3c..0x40].copy_from_slice(b"EDE\x01");
    rom
}

const CLOCK_REPLY: u32 = RDP_LIST + 64;

#[test]
fn a_replay_boots_the_clock_its_recording_names() {
    let scratch = Scratch::new("clock-replay");
    let rom_bytes = clock_image();
    let rom = scratch.file("clock.z64", &rom_bytes);
    let program = sha256_hex(&rom_bytes);
    // The guest's read reply: the time block, then the running status.
    let read = |script: Option<&str>| {
        let range = format!("{:#x}:9", CLOCK_REPLY + 8);
        let mut args = vec!["--fields", "1", "--memory", &range];
        let input = script.map(|text| scratch.file("clock.script", text.as_bytes()));
        if let Some(input) = &input {
            args.extend(["--input", input.to_str().unwrap()]);
        }
        let (output, json) = run_json(&rom, &args);
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        (output.status.success(), json, stderr)
    };
    let reply = |json: &Value| json["memory"][0]["sha256"].as_str().unwrap().to_owned();

    // Without a script the clock starts at 2000-01-01 00:00:00 Saturday.
    let (ok, json, _) = read(None);
    assert!(ok, "{json}");
    assert_eq!(
        reply(&json),
        sha256_hex(&[0x00, 0x00, 0x80, 0x01, 0x06, 0x01, 0x00, 0x01, 0x00])
    );
    // A recorded clock of 2026-12-13 15:04:05 Sunday is what the guest reads.
    let blocks = format!("{}{}", "00".repeat(16), "0504951300122601");
    let (ok, json, _) = read(Some(&format!(
        "program {program}\nstart boot clock {blocks}\n0 0x0000 0 0\n"
    )));
    assert!(ok, "{json}");
    assert_eq!(
        reply(&json),
        sha256_hex(&[0x05, 0x04, 0x95, 0x13, 0x00, 0x12, 0x26, 0x01, 0x00])
    );
    // A recording without a clock does not replay on a cartridge with one.
    let (ok, json, stderr) = read(Some(&format!("program {program}\nstart boot\n")));
    assert!(!ok, "{json}");
    assert!(
        stderr.contains("but this run is `start boot clock "),
        "{stderr}"
    );
}

#[test]
fn a_movie_keeps_the_partial_second_before_a_clock_rollover() {
    let scratch = Scratch::new("movie-clock");
    let rom = scratch.file("clock.z64", &clock_image());
    // One tick before 15:04:06. By the first Joybus read, seconds must be 06.
    let start = format!(
        "start boot clock {}0504951300122601 ticks 93749999",
        "00".repeat(16)
    );
    let input = scratch.file("clock.script", format!("{start}\n").as_bytes());
    let path = scratch.0.join("clock.movie");
    let movie = path.to_str().unwrap();
    let range = format!("{:#x}:9", CLOCK_REPLY + 8);
    let (output, recorded) = run_json(
        &rom,
        &[
            "--fields",
            "2",
            "--input",
            input.to_str().unwrap(),
            "--movie-out",
            movie,
            "--memory",
            &range,
        ],
    );
    assert!(output.status.success(), "{recorded}");
    assert_eq!(
        recorded["memory"][0]["sha256"],
        sha256_hex(&[0x06, 0x04, 0x95, 0x13, 0x00, 0x12, 0x26, 0x01, 0x00])
    );
    let text = std::fs::read_to_string(movie).unwrap();
    assert!(text.lines().any(|line| line == start));
    let (output, replay) = run_json(&rom, &["--movie", movie]);
    assert!(output.status.success(), "{replay}");
    assert_eq!(replay["movie"]["result"], "complete");
    assert_eq!(replay["movie"]["matched"], 2);
    assert!(recorded["state_digest"].is_string());
    assert_eq!(replay["state_digest"], recorded["state_digest"]);

    let rounded = scratch.file(
        "rounded.movie",
        text.replace(" ticks 93749999", "").as_bytes(),
    );
    let (output, replay) = run_json(&rom, &["--movie", rounded.to_str().unwrap()]);
    assert!(!output.status.success());
    assert_eq!(replay["movie"]["divergence"]["request"], 0, "{replay}");
}

fn hex_u32(value: &Value) -> u32 {
    u32::from_str_radix(value.as_str().unwrap().trim_start_matches("0x"), 16).unwrap()
}

#[test]
fn the_code_record_names_the_boot_load_and_the_lines_that_ran() {
    let scratch = Scratch::new("code-record");
    let image = green_image();
    let rom = scratch.file("green.z64", &image);
    let record = scratch.0.join("code.jsonl");
    let record_arg = record.to_str().unwrap();
    let (output, json) = run_json(&rom, &["--fields", "2", "--code-record", record_arg]);
    assert!(output.status.success(), "{json}");
    let text = std::fs::read_to_string(&record).unwrap();
    let entries: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let ticks: Vec<u64> = entries
        .iter()
        .map(|entry| {
            let body = entry.get("load").or_else(|| entry.get("line")).unwrap();
            body["ticks"].as_u64().unwrap()
        })
        .collect();
    assert!(ticks.is_sorted(), "{ticks:?}");
    let loads: Vec<&Value> = entries
        .iter()
        .filter_map(|entry| entry.get("load"))
        .collect();
    let lines: Vec<&Value> = entries
        .iter()
        .filter_map(|entry| entry.get("line"))
        .collect();
    // IPL3 copies the payload, which follows the 4 KiB header and boot code,
    // from the cartridge to RDRAM before jumping to it.
    let boot_load = loads
        .iter()
        .find(|load| hex_u32(&load["dram"]) == SEGMENT)
        .unwrap_or_else(|| panic!("{loads:?}"));
    assert_eq!(hex_u32(&boot_load["cartridge"]), 0x1000_1000);
    let first_payload_line: String = image[0x1000..0x1020]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert!(
        lines
            .iter()
            .any(|line| hex_u32(&line["physical"]) == SEGMENT
                && line["bytes"] == first_payload_line.as_str()),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .all(|line| hex_u32(&line["physical"]).is_multiple_of(32)
                && line["bytes"].as_str().unwrap().len() == 64
                && line.get("stores").is_none())
    );
    // Without store attribution, each listed line was a change at least once.
    let changes = json["code_record"]["changes"].as_u64().unwrap();
    assert!(changes >= lines.len() as u64, "{json}");
    assert_eq!(
        json["code_record"],
        serde_json::json!({
            "lines": lines.len(),
            "changes": changes,
            "loads": loads.len(),
            "reads": 0,
            "dropped": 0,
            "written": true,
            "stores": false,
        })
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&record).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "{mode:o}");
    }
}

/// Physical address the payload builds its last loop at, past the payload.
const BUILT: u32 = 0x2000;

#[test]
fn code_stores_name_the_cpu_store_behind_built_code_and_none_for_loaded_code() {
    let scratch = Scratch::new("code-stores");
    // Draw, start the VI, then write `beq zero, zero, self; nop` to cached
    // RDRAM, write the line back and jump to it.
    let mut code = [cpu_fill_green(), video()].concat();
    code.extend([0x3c08_8000, 0x3508_0000 | BUILT]); // t0 = KSEG0 BUILT
    code.extend(store(0, IDLE[0]));
    let first_store = 0x8000_0000 | (SEGMENT + 4 * (code.len() as u32 - 1));
    code.extend(store(4, IDLE[1]));
    let second_store = first_store + 12;
    code.extend([0xbd19_0000, 0x0100_0008, 0]); // cache 0x19, 0(t0); jr t0
    let rom = scratch.file("built.z64", &image(&code, &[]));
    let record = scratch.0.join("code.jsonl");
    let record_arg = record.to_str().unwrap();
    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "2",
            "--code-record",
            record_arg,
            "--code-stores",
        ],
    );
    assert!(output.status.success(), "{json}");
    assert_eq!(json["code_record"]["stores"], true);
    let lines: Vec<Value> = std::fs::read_to_string(&record)
        .unwrap()
        .lines()
        .filter_map(|line| {
            serde_json::from_str::<Value>(line)
                .unwrap()
                .get("line")
                .cloned()
        })
        .collect();
    let built = lines
        .iter()
        .find(|line| hex_u32(&line["physical"]) == BUILT)
        .unwrap_or_else(|| panic!("{lines:?}"));
    let mut expected = vec![Value::Null; 8];
    expected[0] = format!("0x{first_store:08X}").into();
    expected[1] = format!("0x{second_store:08X}").into();
    assert_eq!(built["stores"], Value::from(expected), "{built}");
    // The payload arrived by PI DMA, so no CPU store wrote its lines.
    let payload: Vec<&Value> = lines
        .iter()
        .filter(|line| (SEGMENT..PAYLOAD_END).contains(&hex_u32(&line["physical"])))
        .collect();
    assert!(!payload.is_empty());
    for line in payload {
        assert_eq!(line["stores"], Value::from(vec![Value::Null; 8]), "{line}");
    }
}

/// Physical address the next test DMAs its encoded blob to.
const BLOB_DRAM: u32 = 0x3000;
/// The XOR key that decodes the blob.
const BLOB_KEY: u32 = 0x5a5a_5a5a;

#[test]
fn code_stores_name_the_cartridge_bytes_a_decoder_read() {
    let scratch = Scratch::new("code-reads");
    // DMA an encoded blob from after the payload, XOR-decode it with a CPU
    // loop into a code line, write the line back and run it.
    let decoded = [IDLE[0], IDLE[1], 0, 0];
    let mut code = vec![0x3c08_a460]; // lui t0, PI
    code.extend(store(0x00, BLOB_DRAM)); // PI_DRAM_ADDR
    let blob_cartridge = 0x1000_0000 + 0x1000 + (PAYLOAD_END - SEGMENT);
    code.extend(store(0x04, blob_cartridge)); // PI_CART_ADDR
    code.extend(store(0x0c, 4 * decoded.len() as u32 - 1)); // PI_WR_LEN
    code.extend([
        0x8d09_0010, // wait: lw t1, PI_STATUS(t0)
        0x3129_0003, // andi t1, t1, 3 (DMA or I/O busy)
        0x1520_fffd, // bne t1, zero, wait
        0,
        0x3c0a_8000, // t2 = KSEG0 BLOB_DRAM
        0x354a_0000 | BLOB_DRAM,
        0x3c0b_8000, // t3 = KSEG0 BUILT
        0x356b_0000 | BUILT,
        0x240c_0000 | decoded.len() as u32, // t4 = words
        0x3c0d_0000 | BLOB_KEY >> 16,       // t5 = key
        0x35ad_0000 | BLOB_KEY & 0xffff,
    ]);
    let read_pc = 0x8000_0000 | (SEGMENT + 4 * code.len() as u32);
    code.extend([
        0x8d4e_0000, // loop: lw t6, 0(t2)
        0x01cd_7026, // xor t6, t6, t5
        0xad6e_0000, // sw t6, 0(t3)
        0x254a_0004, // addiu t2, t2, 4
        0x256b_0004, // addiu t3, t3, 4
        0x258c_ffff, // addiu t4, t4, -1
        0x1580_fff9, // bne t4, zero, loop
        0,
    ]);
    let store_pc = read_pc + 8;
    code.extend([0x3c08_8000, 0x3508_0000 | BUILT]); // t0 = KSEG0 BUILT
    code.extend([0xbd19_0000, 0x0100_0008, 0]); // cache 0x19, 0(t0); jr t0
    let mut rom = image(&code, &[]);
    assert_eq!(rom.len() as u32, blob_cartridge - 0x1000_0000);
    rom.extend(
        decoded
            .iter()
            .flat_map(|word| (word ^ BLOB_KEY).to_be_bytes()),
    );
    let rom = scratch.file("decoder.z64", &rom);
    let record = scratch.0.join("code.jsonl");
    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "2",
            "--code-record",
            record.to_str().unwrap(),
            "--code-stores",
        ],
    );
    assert!(output.status.success(), "{json}");
    let entries: Vec<Value> = std::fs::read_to_string(&record)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        json["code_record"]["reads"],
        entries
            .iter()
            .filter(|entry| entry.get("read").is_some())
            .count()
    );
    let built = entries
        .iter()
        .filter_map(|entry| entry.get("line"))
        .find(|line| hex_u32(&line["physical"]) == BUILT)
        .unwrap_or_else(|| panic!("{entries:?}"));
    let mut expected = vec![Value::Null; 8];
    expected[..4].fill(format!("0x{store_pc:08X}").into());
    assert_eq!(built["stores"], Value::from(expected), "{built}");
    // The decoder's load read the whole blob, and only the blob.
    let reads: Vec<&Value> = entries
        .iter()
        .filter_map(|entry| entry.get("read"))
        .filter(|read| hex_u32(&read["pc"]) == read_pc)
        .collect();
    assert_eq!(reads.len(), 1, "{entries:?}");
    assert_eq!(hex_u32(&reads[0]["cartridge"]), blob_cartridge);
    assert_eq!(reads[0]["length"], 4 * decoded.len());
    assert!(reads[0]["ticks"].as_u64() <= built["ticks"].as_u64());
    // Recording leaves the guest alike.
    let (plain, plain_json) = run_json(&rom, &["--fields", "2"]);
    assert!(plain.status.success(), "{plain_json}");
    assert!(json["state_digest"].is_string(), "{json}");
    assert_eq!(plain_json["state_digest"], json["state_digest"]);
}

#[test]
fn code_stores_name_the_cartridge_bytes_of_each_load_path() {
    let scratch = Scratch::new("code-read-paths");
    // DMA 16 distinct bytes, then read them once per load kind and mapping.
    // Each PC must name exactly the cartridge bytes it received.
    let mut code = vec![0x3c08_a460]; // lui t0, PI
    code.extend(store(0x00, BLOB_DRAM));
    let blob_cartridge = 0x1000_0000 + 0x1000 + (PAYLOAD_END - SEGMENT);
    code.extend(store(0x04, blob_cartridge));
    code.extend(store(0x0c, 16 - 1));
    code.extend([
        0x8d09_0010, // wait: lw t1, PI_STATUS(t0)
        0x3129_0003, // andi t1, t1, 3
        0x1520_fffd, // bne t1, zero, wait
        0,
        0x3c0a_8000, // t2 = KSEG0 blob
        0x354a_0000 | BLOB_DRAM,
        0x3c0b_a000, // t3 = KSEG1 blob
        0x356b_0000 | BLOB_DRAM,
    ]);
    let first = 0x8000_0000 | (SEGMENT + 4 * code.len() as u32);
    // (instruction, blob offset and length it reads from the cartridge)
    let loads: [(u32, Option<(u32, u64)>); 11] = [
        (0x914f_0000, Some((0, 1))),  // lbu t7, 0(t2)
        (0x894f_0001, Some((1, 3))),  // lwl t7, 1(t2)
        (0x994f_0004, Some((4, 1))),  // lwr t7, 4(t2)
        (0x8d6f_0008, Some((8, 4))),  // lw t7, 8(t3), uncached
        (0xdd6f_0008, Some((8, 8))),  // ld t7, 8(t3), uncached
        (0x956f_000e, Some((14, 2))), // lhu t7, 14(t3), uncached
        (0x896f_0006, Some((6, 2))),  // lwl t7, 6(t3), uncached
        (0xc14f_000c, Some((12, 4))), // ll t7, 12(t2)
        (0x914f_0000, Some((0, 1))),  // lbu t7, 0(t2) again
        (0xa14f_0000, None),          // sb t7, 0(t2): the same value
        (0x914f_0000, None),          // lbu t7, 0(t2): now CPU-written
    ];
    code.extend(loads.iter().map(|(word, _)| *word));
    code.extend(IDLE);
    let mut rom = image(&code, &[]);
    assert_eq!(rom.len() as u32, blob_cartridge - 0x1000_0000);
    rom.extend(0xa0u8..0xb0);
    let rom = scratch.file("paths.z64", &rom);
    let record = scratch.0.join("code.jsonl");
    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "2",
            "--code-record",
            record.to_str().unwrap(),
            "--code-stores",
        ],
    );
    assert!(output.status.success(), "{json}");
    let reads: Vec<(u32, u32, u64)> = std::fs::read_to_string(&record)
        .unwrap()
        .lines()
        .filter_map(|line| {
            serde_json::from_str::<Value>(line)
                .unwrap()
                .get("read")
                .cloned()
        })
        .map(|read| {
            (
                hex_u32(&read["pc"]),
                hex_u32(&read["cartridge"]),
                read["length"].as_u64().unwrap(),
            )
        })
        .collect();
    let mut expected: Vec<(u32, u32, u64)> = loads
        .iter()
        .enumerate()
        .filter_map(|(index, (_, read))| {
            read.map(|(offset, length)| (first + 4 * index as u32, blob_cartridge + offset, length))
        })
        .collect();
    expected.sort();
    let mut reads = reads;
    reads.sort();
    // Nothing else, not even the boot code, read cartridge bytes.
    assert_eq!(reads, expected);
}

/// `jal` to a KSEG0 address in the same 256 MiB region.
fn jal(target: u32) -> u32 {
    0x0c00_0000 | (target >> 2) & 0x03ff_ffff
}

/// A decoder that streams an encoded blob through an 8-byte buffer, which a
/// routine outside it refills by PI DMA, and decodes it with a key that the
/// main program stored. Returns the image, the decoder's PC range, the
/// blob's cartridge address and the key's virtual address.
fn streamed_decoder(key: u32, blob: &[u32]) -> (Vec<u8>, std::ops::Range<u32>, u32, u32) {
    const KEY: u32 = 0x8000_4000;
    let blob_cartridge = 0x1000_0000 + 0x1000 + (PAYLOAD_END - SEGMENT);
    let base = 0x8000_0000 | SEGMENT;
    // Main: store the key, call the decoder, run what it built.
    let main_words = 16;
    let decoder = base + 4 * main_words;
    let decoder_words = 21;
    let refill = decoder + 4 * decoder_words;
    let mut code = vec![
        0x3c08_8000,             // lui t0, 0x8000
        0x3c09_0000 | key >> 16, // t1 = key
        0x3529_0000 | key & 0xffff,
        0xad09_0000 | (KEY & 0xffff),       // sw t1, KEY(t0)
        0x3c10_0000 | blob_cartridge >> 16, // s0 = blob
        0x3610_0000 | blob_cartridge & 0xffff,
        0x3c11_8000, // s1 = KSEG0 BUILT
        0x3631_0000 | BUILT,
        jal(decoder),
        0x2412_0000 | blob.len() as u32, // s2 = words
        0x3c08_8000,                     // lui t0, 0x8000
        0xbd19_0000 | BUILT,             // cache 0x19, BUILT(t0)
        0xbd19_0010 | BUILT,             // and its second data line
        0x3508_0000 | BUILT,             // t0 = KSEG0 BUILT
        0x0100_0008,                     // jr t0
        0,
    ];
    assert_eq!(code.len() as u32, main_words);
    code.extend([
        0x03e0_a025,                  // decoder: or s4, ra, zero
        0x3c08_8000,                  // lui t0, 0x8000
        0x8d13_0000 | (KEY & 0xffff), // lw s3, KEY(t0)
        0x0200_2025,                  // chunk: or a0, s0, zero
        jal(refill),
        0,
        0x3c09_a000, // t1 = KSEG1 buffer
        0x3529_0000 | BLOB_DRAM,
        0x8d2a_0000, // lw t2, 0(t1)
        0x0153_5026, // xor t2, t2, s3
        0xae2a_0000, // sw t2, 0(s1)
        0x8d2a_0004, // lw t2, 4(t1)
        0x0153_5026, // xor t2, t2, s3
        0xae2a_0004, // sw t2, 4(s1)
        0x2610_0008, // addiu s0, s0, 8
        0x2631_0008, // addiu s1, s1, 8
        0x2652_fffe, // addiu s2, s2, -2
        0x1640_fff1, // bne s2, zero, chunk
        0,
        0x0280_0008, // jr s4
        0,
    ]);
    assert_eq!(code.len() as u32, main_words + decoder_words);
    code.extend([
        0x3c08_a460,             // refill: lui t0, PI
        0x3409_0000 | BLOB_DRAM, // ori t1, zero, BLOB_DRAM
        0xad09_0000,             // sw t1, PI_DRAM_ADDR(t0)
        0xad04_0004,             // sw a0, PI_CART_ADDR(t0)
        0x3409_0007,             // ori t1, zero, 7
        0xad09_000c,             // sw t1, PI_WR_LEN(t0)
        0x8d09_0010,             // wait: lw t1, PI_STATUS(t0)
        0x3129_0003,             // andi t1, t1, 3
        0x1520_fffd,             // bne t1, zero, wait
        0,
        0x03e0_0008, // jr ra
        0,
    ]);
    let mut rom = image(&code, &[]);
    assert_eq!(rom.len() as u32, blob_cartridge - 0x1000_0000);
    rom.extend(blob.iter().flat_map(|word| (word ^ key).to_be_bytes()));
    (rom, decoder..refill, blob_cartridge, KEY)
}

#[test]
fn code_replay_rebuilds_streamed_code_from_cartridge_bytes() {
    let scratch = Scratch::new("code-replay");
    // Non-zero words after the idle loop, so a zero RAM cannot match them.
    let built = [IDLE[0], IDLE[1], 0x2401_1234, 0x2402_5678];
    let (rom, range, _, _) = streamed_decoder(0x5a5a_5a5a, &built);
    let rom = scratch.file("streamed.z64", &rom);
    let record = scratch.0.join("code.jsonl");
    let range_arg = format!("{:x}:{:x}", range.start, range.end);
    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "2",
            "--code-record",
            record.to_str().unwrap(),
            "--code-stores",
            "--code-replay",
            &range_arg,
        ],
    );
    assert!(output.status.success(), "{json}");
    let replay = &json["code_replay"];
    // One entry, then one re-entry after each of the two refills.
    assert_eq!(replay["segments"], 3, "{replay}");
    assert_eq!(replay["captured_steps"], 37, "{replay}");
    assert_eq!(
        replay["captured_steps"], replay["replayed_steps"],
        "{replay}"
    );
    // The key is the only input that is neither cartridge bytes nor the
    // decoder's own output.
    assert_eq!(replay["external_addresses"], 4, "{replay}");
    assert_eq!(replay["external_bytes"], 4, "{replay}");
    assert_eq!(replay["register_mismatches"], 0, "{replay}");
    assert_eq!(replay["exit_mismatches"], 0, "{replay}");
    assert_eq!(replay["dropped"], 0, "{replay}");
    assert!(replay["rom_bytes"].as_u64().unwrap() >= 16, "{replay}");
    assert_eq!(replay["words_checked"], 4, "{replay}");
    assert_eq!(replay["words_matched"], 4, "{replay}");
    // The guest itself decoded the blob, so the replay matched real output.
    let line = std::fs::read_to_string(&record)
        .unwrap()
        .lines()
        .filter_map(|line| {
            serde_json::from_str::<Value>(line)
                .unwrap()
                .get("line")
                .cloned()
        })
        .find(|line| hex_u32(&line["physical"]) == BUILT)
        .unwrap();
    let decoded: String = built
        .iter()
        .flat_map(|word| word.to_be_bytes())
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert!(
        line["bytes"].as_str().unwrap().starts_with(&decoded),
        "{line}"
    );
    for store in &line["stores"].as_array().unwrap()[..4] {
        assert!(range.contains(&hex_u32(store)), "{line}");
    }
}

#[test]
fn code_replay_out_lists_reproduced_lines_and_code_verify_checks_a_later_run() {
    let scratch = Scratch::new("code-replay-out");
    // A whole decoded line, so the file can list it.
    let built = [
        IDLE[0],
        IDLE[1],
        0x2401_1234,
        0x2402_5678,
        0x2403_9abc,
        0x2404_def0,
        0x2405_1357,
        0x2406_2468,
    ];
    let (rom, range, _, _) = streamed_decoder(0x5a5a_5a5a, &built);
    let rom = scratch.file("streamed.z64", &rom);
    let out = scratch.0.join("replay.json");
    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "2",
            "--code-record",
            scratch.0.join("a.jsonl").to_str().unwrap(),
            "--code-stores",
            "--code-replay",
            &format!("{:x}:{:x}", range.start, range.end),
            "--code-replay-out",
            out.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{json}");
    // The decoded line is the replay's. Boot code that the PI copied from
    // the cartridge and nothing changed is verified by the image.
    let counts = &json["code_replay_out"];
    assert_eq!(counts["replay_versions"], 1, "{json}");
    // The replay's own counts keep their earlier meaning.
    let replay_out = &json["code_replay"]["out"];
    assert_eq!(
        (
            &replay_out["listed_versions"],
            &replay_out["partial_versions"]
        ),
        (&1.into(), &0.into())
    );
    assert_eq!(counts["partial_versions"], 0, "{json}");
    let listed = counts["listed_versions"].as_u64().unwrap();
    assert!(counts["image_versions"].as_u64().unwrap() > 0, "{json}");
    let file: Value = serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
    let lines = file["lines"].as_array().unwrap();
    assert_eq!(lines.len() as u64, listed);
    let by_replay: Vec<_> = (lines.iter())
        .filter(|line| line["verified_by"] == "replay")
        .collect();
    assert_eq!(by_replay.len(), 1);
    assert_eq!(hex_u32(&by_replay[0]["physical"]), BUILT);
    // Built once: one open lifetime, replacing no earlier fill.
    assert_eq!(by_replay[0]["lifetimes"].as_array().unwrap().len(), 1);
    assert_eq!(by_replay[0]["lifetimes"][0][1], Value::Null);

    // Without a replay, the same run lists the image's versions alone.
    let image_only = scratch.0.join("image.json");
    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "2",
            "--code-record",
            scratch.0.join("image.jsonl").to_str().unwrap(),
            "--code-stores",
            "--code-replay-out",
            image_only.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{json}");
    assert_eq!(json["code_replay_out"]["replay_versions"], 0, "{json}");
    assert_eq!(json["code_replay"], Value::Null, "{json}");
    assert_eq!(
        json["code_replay_out"]["image_versions"],
        counts["image_versions"]
    );
    let file: Value = serde_json::from_str(&std::fs::read_to_string(&image_only).unwrap()).unwrap();
    assert_eq!(file["range"], Value::Null);

    // A later ordinary run, with and without the check.
    let verify = |name: &str, rom: &Path, metadata: &Path| {
        let (output, mut json) = run_json(
            rom,
            &[
                "--fields",
                "2",
                "--code-record",
                scratch.0.join(format!("{name}.jsonl")).to_str().unwrap(),
                "--code-verify",
                metadata.to_str().unwrap(),
            ],
        );
        assert!(output.status.success(), "{json}");
        (json["code_verify"].take(), json["state_digest"].take())
    };
    let plain_record = scratch.0.join("plain.jsonl");
    let (_, mut plain) = run_json(
        &rom,
        &[
            "--fields",
            "2",
            "--code-record",
            plain_record.to_str().unwrap(),
        ],
    );
    let (report, digest) = verify("b", &rom, &out);
    assert_eq!(report["status"], "accepted", "{report}");
    assert_eq!(report["verified"], listed, "{report}");
    assert_eq!(report["outside_lifetime"], 0, "{report}");
    // Each listed line was filled once, so no change had an earlier fill.
    assert_eq!(report["verified_by_bytes"], listed, "{report}");
    assert_eq!(report["changed"], 0, "{report}");
    assert_eq!(report["record_dropped"], 0, "{report}");
    // The check never changes execution.
    assert_eq!(digest, plain["state_digest"].take());

    // Edited bytes: the line is listed, but with another digest.
    let edited = scratch.0.join("edited.json");
    let text = std::fs::read_to_string(&out).unwrap();
    let digest_at = text.find("\"sha256\": \"").unwrap() + 11;
    let mut bytes = text.into_bytes();
    bytes[digest_at] = if bytes[digest_at] == b'0' { b'1' } else { b'0' };
    std::fs::write(&edited, bytes).unwrap();
    let (report, _) = verify("c", &rom, &edited);
    assert_eq!(report["status"], "accepted", "{report}");
    assert_eq!(
        (&report["verified"], &report["changed"]),
        (&(listed - 1).into(), &1.into())
    );

    // Another image, a missing file and a malformed file are rejected.
    let (other, ..) = streamed_decoder(0x1234_5678, &built);
    let other = scratch.file("other.z64", &other);
    let (report, _) = verify("d", &other, &out);
    assert_eq!(report["status"], "rejected", "{report}");
    assert_eq!(report["reason"], "written for another image");
    let (report, _) = verify("e", &rom, &scratch.0.join("absent.json"));
    assert_eq!(report["reason"], "absent", "{report}");
    let malformed = scratch.file("malformed.json", b"{\"format\":");
    let (report, _) = verify("f", &rom, &malformed);
    assert!(
        report["reason"].as_str().unwrap().starts_with("malformed"),
        "{report}"
    );
}

/// Check the replay and metadata for the one line written at BUILT.
/// Return the full report and record for comparing capture boundaries.
fn replay_pi_fill(
    rom: &Path,
    record: &Path,
    start: u32,
    end: u32,
    matched: u32,
    proof: Option<&str>,
) -> (Value, Vec<u8>) {
    let out = record.with_extension("json");
    let (output, json) = run_json(
        rom,
        &[
            "--fields",
            "1",
            "--code-record",
            record.to_str().unwrap(),
            "--code-stores",
            "--code-replay",
            &format!("{start:x}:{end:x}"),
            "--code-replay-out",
            out.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{json}");
    let replay = &json["code_replay"];
    assert_eq!(replay["replayed_steps"], replay["captured_steps"]);
    for key in [
        "register_mismatches",
        "exit_mismatches",
        "external_bytes",
        "dropped",
    ] {
        assert_eq!(replay[key], 0);
    }
    assert_eq!(replay["words_checked"], 8);
    assert_eq!(replay["words_matched"], matched, "{replay}");
    let file: Value = serde_json::from_slice(&std::fs::read(out).unwrap()).unwrap();
    let listed = file["lines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|line| hex_u32(&line["physical"]) == BUILT);
    assert_eq!(
        listed.map(|line| line["verified_by"].as_str().unwrap()),
        proof
    );
    assert_eq!(
        json["code_replay_out"]["replay_versions"],
        u64::from(proof == Some("replay"))
    );
    (json, std::fs::read(record).unwrap())
}

#[test]
fn code_replay_orders_a_live_pi_copy_against_stores_inside_the_producer() {
    let scratch = Scratch::new("replay-active-pi");
    let word = 0x2402_0042; // addiu v0, zero, 66
    for cpu_first in [true, false] {
        let mut code = vec![0x3c10_a000, 0x3c08_a460]; // s0 = KSEG1, t0 = PI
        // Leave the transfer in flight while the producer starts.
        code.extend(store(20, 255));
        code.extend(store(24, 255));
        code.extend(store(0, BUILT));
        code.extend(store(4, 0x1000_1000 + RDP_LIST - SEGMENT));
        code.extend(store(12, 7));
        let start = (0x8000_0000 | SEGMENT) + 4 * code.len() as u32;
        // Wait without reading PI registers. Only the order of the
        // producer's stores and the incoming eight bytes differs.
        let wait = [0x340a_1000, 0x254a_ffff, 0x1540_fffe, 0];
        if !cpu_first {
            code.extend(wait);
        }
        code.extend([0x3c09_2402, 0x3529_0042]); // t1 = word
        code.extend((0..32).step_by(4).map(|off| 0xae09_0000 | (BUILT + off)));
        if cpu_first {
            code.extend(wait);
        }
        let fill = (0x8000_0000 | SEGMENT) + 4 * code.len() as u32;
        code.push(0xbe14_0000 | BUILT); // cache Fill I, BUILT(s0)
        code.extend(video());
        code.extend(IDLE);
        let rom = scratch.file(
            &format!("cpu-first-{cpu_first}.z64"),
            &image(&code, &[word; 8]),
        );

        let capture = |end: u32| {
            let record = scratch.0.join(format!("{cpu_first}-{end}.jsonl"));
            let (matched, proof) = if cpu_first {
                (6, None)
            } else {
                (8, Some("replay"))
            };
            let (mut json, raw) = replay_pi_fill(&rom, &record, start, end, matched, proof);
            let replay = json["code_replay"].take();
            assert_eq!(replay["segments"], 1);
            assert_eq!(
                replay["captured_steps"],
                1 + 4096 * 3 + 10 + (end - fill) / 4
            );
            // Independently confirm which operation last supplied the bytes.
            let line = std::str::from_utf8(&raw)
                .unwrap()
                .lines()
                .filter_map(|row| {
                    serde_json::from_str::<Value>(row)
                        .unwrap()
                        .get("line")
                        .cloned()
                })
                .find(|line| hex_u32(&line["physical"]) == BUILT)
                .unwrap();
            let origins = line["rom"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|word| !word.is_null())
                .count();
            assert_eq!(origins, if cpu_first { 2 } else { 0 });
            (json, raw)
        };
        // Moving the end across the fill cannot change its evidence.
        assert_eq!(capture(fill), capture(fill + 4));
    }
}

#[test]
fn code_replay_counts_a_rom_copy_before_the_fill_even_without_reentry() {
    let scratch = Scratch::new("replay-pi-order");
    let base = 0x8000_0000 | SEGMENT;
    let word = 0x2402_0042; // addiu v0, zero, 66
    for bytes in [8, 32] {
        // The producer stores a line, then calls a routine outside the
        // range. The routine replaces part or all of it with identical
        // cartridge bytes. The line is first filled after the call.
        let mut code = vec![0x3c10_a000, 0x3c09_2402, 0x3529_0042]; // s0 = KSEG1, t1 = word
        code.extend((0..32).step_by(4).map(|off| 0xae09_0000 | (BUILT + off)));
        let call = code.len();
        code.extend([0, 0]);
        let back = base + 4 * code.len() as u32;
        code.extend([0, 0xbe14_0000 | BUILT]); // nop; cache Fill I, BUILT(s0)
        code.extend(video());
        code.extend(IDLE);
        code[call] = jal(base + 4 * code.len() as u32);
        code.push(0x3c08_a460); // t0 = PI
        code.extend(store(0, BUILT));
        code.extend(store(4, 0x1000_1000 + RDP_LIST - SEGMENT));
        code.extend(store(12, bytes - 1));
        code.extend(pi_wait());
        code.extend([0x03e0_0008, 0]); // jr ra; nop
        let rom = scratch.file(&format!("copy-{bytes}.z64"), &image(&code, &[word; 8]));

        let capture = |end: u32| {
            let record = scratch.0.join(format!("{bytes}-{end}.jsonl"));
            let proof = (bytes == 32).then_some("image");
            let (mut json, raw) = replay_pi_fill(&rom, &record, base, end, 8 - bytes / 4, proof);
            let replay = json["code_replay"].take();
            assert_eq!(replay["segments"], if end == back { 1 } else { 2 });
            assert_eq!(replay["captured_steps"], (end - base) / 4);
            (json, raw)
        };
        // Including the NOP on return cannot change the evidence.
        assert_eq!(capture(back), capture(back + 4));
    }
}

#[test]
fn code_replay_needs_a_store_even_when_the_word_is_zero() {
    let scratch = Scratch::new("code-replay-sc");
    // Build an idle loop. LL reads its zero delay slot, SC writes it back.
    let mut code = vec![0x3c08_8000, 0x3508_0000 | BUILT]; // t0 = KSEG0 BUILT
    code.extend(store(0, IDLE[0]));
    code.push(0xad00_0004); // sw zero, 4(t0)
    let ll = 0x8000_0000 | (SEGMENT + 4 * code.len() as u32);
    let sc = ll + 4;
    code.extend([
        0xc109_0004, // ll t1, 4(t0)
        0xe109_0004, // sc t1, 4(t0)
        0xbd19_0000, // cache 0x19, 0(t0)
        0x0100_0008, // jr t0
        0,
    ]);
    let rom = scratch.file("slot.z64", &image(&code, &[]));
    let capture = |start, matched: u32| {
        let record = scratch.0.join(format!("{start:x}.jsonl"));
        let (output, mut json) = run_json(
            &rom,
            &[
                "--fields",
                "1",
                "--code-record",
                record.to_str().unwrap(),
                "--code-stores",
                "--code-replay",
                &format!("{start:x}:{:x}", sc + 4),
            ],
        );
        assert!(output.status.success(), "{json}");
        let replay = json["code_replay"].take();
        let steps = (sc + 4 - start) / 4;
        assert_eq!(replay["segments"], 1, "{replay}");
        assert_eq!(replay["captured_steps"], steps, "{replay}");
        assert_eq!(replay["replayed_steps"], steps, "{replay}");
        for key in ["register_mismatches", "exit_mismatches", "dropped"] {
            assert_eq!(replay[key], 0, "{replay}");
        }
        // Only SC can give a checked word in either range. The guest
        // wrote the slot even in the negative replay control.
        assert_eq!(replay["words_checked"], 1, "{replay}");
        assert_eq!(replay["words_matched"], matched, "{replay}");
        (json, std::fs::read(record).unwrap())
    };
    // Starting replay at SC leaves LLBit clear. Both runs retire SC, but
    // only the replay including LL writes the slot. The guest is unchanged.
    assert_eq!(capture(ll, 1), capture(sc, 0));
}

#[test]
fn code_replay_export_requires_all_eight_words_before_the_fill() {
    let ll = 0xc109_0000; // ll t1, 0(t0)
    let sc = 0xe109_0000; // sc t1, 0(t0)
    check_sc_export("replay-missed-sc", &[ll, sc], 0);
    // SW writes the same bytes before SC.
    check_sc_export("replay-earlier-sw", &[ll, 0xad09_0000, sc], 0);
}

#[test]
fn code_replay_export_requires_the_last_visit_to_the_same_sw() {
    // The loop visits SW twice. Omitting LL redirects only the second
    // visit to scratch. The first SW already supplied the same zero word.
    check_sc_export(
        "replay-repeated-sw",
        &[
            0xc109_0020, // ll t1, 32(t0)
            0xe109_0020, // sc t1, 32(t0)
            0x250a_0000, // addiu t2, t0, 0
            0x240b_0001, // addiu t3, zero, 1
            0x0009_6140, // sll t4, t1, 5
            0xad40_0000, // loop: sw zero, 0(t2)
            0x250a_0020, // addiu t2, t0, 32
            0x014c_5023, // subu t2, t2, t4
            0x1560_fffc, // bne t3, zero, loop
            0x256b_ffff, // addiu t3, t3, -1
        ],
        5,
    );
}

fn check_sc_export(name: &str, stores: &[u32], repeated_steps: u32) {
    let scratch = Scratch::new(name);
    let mut code = vec![0x3c08_a000, 0x3508_0000 | BUILT]; // t0 = uncached BUILT
    let ll = 0x8000_0000 | (SEGMENT + 4 * code.len() as u32);
    code.extend_from_slice(stores);
    code.extend((4u32..32).step_by(4).map(|offset| 0xad00_0000 | offset));
    code.extend([
        0xbd14_0000, // cache Fill I, 0(t0)
        0xad00_0000, // sw zero, 0(t0) too late for the fill
    ]);
    let end = 0x8000_0000 | (SEGMENT + 4 * code.len() as u32);
    code.push(0xad09_0020); // store the guest SC result after the line
    code.extend(video());
    code.extend(IDLE);
    let rom = scratch.file("line.z64", &image(&code, &[]));
    let capture = |start, matched: u32| {
        let record = scratch.0.join(format!("{start:x}.jsonl"));
        let out = scratch.0.join(format!("{start:x}.json"));
        let (output, mut json) = run_json(
            &rom,
            &[
                "--fields",
                "1",
                "--memory",
                &format!("0x{BUILT:x}:36"),
                "--code-record",
                record.to_str().unwrap(),
                "--code-stores",
                "--code-replay",
                &format!("{start:x}:{end:x}"),
                "--code-replay-out",
                out.to_str().unwrap(),
            ],
        );
        assert!(output.status.success(), "{json}");
        let mut expected = [0; 36];
        expected[35] = 1;
        assert_eq!(json["memory"][0]["sha256"], sha256_hex(&expected));
        let replay = json["code_replay"].take();
        assert_eq!(replay["segments"], 1);
        assert_eq!(replay["captured_steps"], (end - start) / 4 + repeated_steps);
        assert_eq!(replay["replayed_steps"], replay["captured_steps"]);
        for key in ["register_mismatches", "exit_mismatches", "dropped"] {
            assert_eq!(replay[key], 0);
        }
        let exported: Value = serde_json::from_slice(&std::fs::read(out).unwrap()).unwrap();
        let lines = exported["lines"].as_array().unwrap();
        let listed = lines
            .iter()
            .find(|line| hex_u32(&line["physical"]) == BUILT);
        assert_eq!(listed.is_some(), matched == 8, "{replay}");
        if let Some(line) = listed {
            assert_eq!(line["verified_by"], "replay");
            assert_eq!(line["sha256"], sha256_hex(&expected[..32]));
        }
        assert_eq!(replay["words_checked"], 8);
        assert_eq!(replay["words_matched"], matched);
        let counts = json["code_replay_out"].take();
        assert_eq!(counts["replay_versions"], u32::from(listed.is_some()));
        assert_eq!(counts["partial_versions"], u32::from(matched != 8));
        (json, std::fs::read(record).unwrap())
    };
    // Without LL, replay's SC fails. Neither an earlier identical SW nor
    // the one after the fill can verify that word. The guest stays the same.
    assert_eq!(capture(ll, 8), capture(ll + 4, 7));
}

#[test]
fn code_replay_needs_fresh_stores_to_verify_a_restored_line() {
    let scratch = Scratch::new("replay-restored-line");
    let mut code = video();
    code.extend(store(0x18, 127)); // short fields
    code.extend([
        0x3c08_8000,
        0x3508_0000 | BUILT, // t0 = KSEG0 BUILT
        0x3c0b_1000,
        0x356b_ffff, // t3 = idle branch
        0x1000_0010, // first run the store in the branch slot below
        0,
        0x3c0a_0001, // wait past the first field and the restore
        0x254a_ffff,
        0x1540_fffe,
        0,
    ]);
    let ll = 0x8000_0000 | (SEGMENT + 4 * code.len() as u32);
    code.extend([
        0xc109_0004, // ll t1, 4(t0)
        0xe109_0004, // sc t1, 4(t0)
        0xad0b_0000, // idle branch
    ]);
    code.extend((8u32..32).step_by(4).map(|offset| 0xad00_0000 | offset));
    code.extend([
        0x1000_0003, // publish the line and jump to it
        0,
        0x1000_fff0, // back to the countdown
        0xad00_0004, // sw zero, 4(t0) before restore
    ]);
    let end = 0x8000_0000 | (SEGMENT + 4 * code.len() as u32);
    code.extend([
        0xad09_0020, // save the SC result just past the line
        0xbd19_0000,
        0xbd19_0010,
        0xbd19_0020,
        0x0100_0008,
        0,
    ]);
    let rom = scratch.file("line.z64", &image(&code, &[]));
    let capture = |start, matched: u32| {
        let record = scratch.0.join(format!("{start:x}.jsonl"));
        let out = scratch.0.join(format!("{start:x}.json"));
        let (output, mut json) = run_json(
            &rom,
            &[
                "--fields",
                "2",
                "--roundtrip-after",
                "1",
                "--memory",
                &format!("0x{BUILT:x}:36"),
                "--code-record",
                record.to_str().unwrap(),
                "--code-stores",
                "--code-replay",
                &format!("{start:x}:{end:x}"),
                "--code-replay-out",
                out.to_str().unwrap(),
            ],
        );
        assert!(output.status.success(), "{json}");
        assert_eq!(json["roundtrip"]["status"], "restored");
        let replay = json["code_replay"].take();
        assert_eq!(replay["segments"], 2);
        assert_eq!(replay["captured_steps"], (end - start) / 4);
        assert_eq!(replay["replayed_steps"], replay["captured_steps"]);
        for key in ["register_mismatches", "exit_mismatches", "dropped"] {
            assert_eq!(replay[key], 0, "{replay}");
        }
        // The guest published the idle loop and SC returned one.
        let mut expected = [0_u8; 36];
        expected[..4].copy_from_slice(&IDLE[0].to_be_bytes());
        expected[35] = 1;
        assert_eq!(json["memory"][0]["sha256"], sha256_hex(&expected));
        assert_eq!(replay["external_bytes"], if start == ll { 4 } else { 0 });
        assert_eq!(replay["words_checked"], 8);
        assert_eq!(replay["words_matched"], matched);
        let exported: Value = serde_json::from_slice(&std::fs::read(out).unwrap()).unwrap();
        let lines = exported["lines"].as_array().unwrap();
        let listed = lines.iter().any(|l| hex_u32(&l["physical"]) == BUILT);
        assert_eq!(listed, matched == 8);
        assert_eq!(
            json["code_replay_out"].take()["replay_versions"],
            u32::from(listed)
        );
        (json, std::fs::read(record).unwrap())
    };
    // Replaying SC without LL cannot use the earlier store as evidence.
    assert_eq!(capture(ll, 8), capture(ll + 4, 7));
}

#[test]
fn code_stores_need_a_code_record() {
    let scratch = Scratch::new("code-stores-alone");
    let rom = scratch.file("green.z64", &green_image());
    let output = Command::new(env!("CARGO_BIN_EXE_pinch64"))
        .args(["cartridge", "run", "--fields", "1", "--code-stores"])
        .arg(&rom)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--code-record"));
}

#[test]
fn the_code_record_refuses_an_existing_file_or_another_output_before_running() {
    let scratch = Scratch::new("code-record-refusal");
    let rom = scratch.file("green.z64", &green_image());
    let existing = scratch.file("code.jsonl", b"earlier");
    let (output, json) = run_json(
        &rom,
        &["--fields", "1", "--code-record", existing.to_str().unwrap()],
    );
    assert!(!output.status.success(), "{json}");
    assert_eq!(json["stage"], "output_paths", "{json}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--code-record"), "{stderr}");
    assert_eq!(std::fs::read(&existing).unwrap(), b"earlier");

    let shared = scratch.0.join("shared");
    let shared_arg = shared.to_str().unwrap();
    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "1",
            "--save-out",
            shared_arg,
            "--code-record",
            shared_arg,
        ],
    );
    assert!(!output.status.success(), "{json}");
    assert_eq!(json["stage"], "output_paths", "{json}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("both name"), "{stderr}");
    assert!(!shared.exists());
}

#[test]
fn a_pak_change_swaps_the_slot_between_requests_and_reports_each_step() {
    let scratch = Scratch::new("pak-change");
    // Poll once, then leave SI idle so each change applies on time.
    let code = [poll_four_ports(), video(), IDLE.to_vec()].concat();
    let rom = scratch.file("poll-once.z64", &image(&code, &poll_frame()));
    let card = vec![0x3c; PAK_BYTES];
    let card_file = scratch.file("swap.pak", &card);
    let insert = format!("2:1={}", card_file.display());
    let (output, report) = run_json(
        &rom,
        &[
            "--fields",
            "4",
            "--rumble-pak",
            "--pak-change",
            &insert,
            "--pak-change",
            "1:1=none",
        ],
    );
    assert!(output.status.success(), "{report}");
    let card_sha = sha256_hex(&card);
    assert_eq!(
        report["pak_changes"],
        serde_json::json!([
            {"planned": 1, "request": 1, "port": 1, "change": "none", "outcome": "done"},
            {"planned": 2, "request": 2, "port": 1, "change": "controller", "inserted_sha256": card_sha, "outcome": "done"},
        ])
    );
    // The inserted card is the port's first card, and the guest left it alone.
    assert_eq!(
        report["paks"][0],
        serde_json::json!({"kind": "controller", "initial_sha256": card_sha, "final_sha256": card_sha, "changed": false})
    );
    assert_eq!(std::fs::read(&card_file).unwrap(), card);

    // Inserting into an occupied slot is refused and fails the run.
    let (output, report) = run_json(
        &rom,
        &[
            "--fields",
            "2",
            "--rumble-pak",
            "--pak-change",
            &insert.replace("2:", "1:"),
        ],
    );
    assert!(!output.status.success(), "{report}");
    assert_eq!(report["pak_changes"][0]["outcome"], "occupied");

    // After a refusal the port's later changes are skipped, not made.
    let (output, report) = run_json(
        &rom,
        &[
            "--fields",
            "3",
            "--rumble-pak",
            "--pak-change",
            "1:1=rumble",
            "--pak-change",
            "2:1=none",
        ],
    );
    assert!(!output.status.success(), "{report}");
    assert_eq!(
        report["pak_changes"],
        serde_json::json!([
            {"planned": 1, "request": 1, "port": 1, "change": "rumble", "outcome": "occupied"},
            {"planned": 2, "request": 1, "port": 1, "change": "none", "outcome": "skipped"},
        ])
    );
    assert_eq!(report["paks"][0]["kind"], "rumble");

    // One port cannot be given two changes for the same request, even with
    // another port's change between them.
    let output = assert_startup_error(
        &rom,
        &[
            "--fields",
            "3",
            "--rumble-pak",
            "--port-rumble-pak",
            "2",
            "--pak-change",
            "1:1=none",
            "--pak-change",
            "1:2=none",
            "--pak-change",
            "1:1=rumble",
        ],
        "read_pak",
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--pak-change 1:1 is given twice"),
        "{stderr}"
    );

    // A guest that keeps SI busy at every boundary leaves the change
    // waiting, which fails the run without touching the slot.
    let busy = scratch.file("poll.z64", &controller_image());
    let (output, report) = run_json(
        &busy,
        &["--fields", "3", "--rumble-pak", "--pak-change", "1:1=none"],
    );
    assert!(!output.status.success(), "{report}");
    assert!(report.get("pak_changes").is_none(), "{report}");
    assert_eq!(report["paks"][0]["kind"], "rumble");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("still waiting for the guest's serial work"),
        "{stderr}"
    );
    // A later change on that port is moved back past the end, and says why.
    let (output, report) = run_json(
        &busy,
        &[
            "--fields",
            "3",
            "--rumble-pak",
            "--pak-change",
            "1:1=none",
            "--pak-change",
            "2:1=rumble",
        ],
    );
    assert!(!output.status.success(), "{report}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("1:1=none: still waiting for the guest's serial work"),
        "{stderr}"
    );
    assert!(
        stderr.contains("2:1=rumble: moved past the end by an earlier change's wait"),
        "{stderr}"
    );

    // A change past the last request is refused before the run.
    assert_startup_error(
        &rom,
        &["--fields", "2", "--rumble-pak", "--pak-change", "2:1=none"],
        "input",
    );

    // A changed port cannot also export its card.
    let out = scratch.0.join("out.pak");
    let out_arg = format!("1={}", out.display());
    assert_startup_error(
        &rom,
        &[
            "--fields",
            "2",
            "--controller-pak",
            card_file.to_str().unwrap(),
            "--pak-out",
            &out_arg,
            "--pak-change",
            "1:1=none",
        ],
        "read_pak",
    );
    assert!(!out.exists());
}

/// Another emulator's SRAM progress, converted by `cartridge migrate-save`,
/// continues in a cold run. A little-endian Mupen64Plus host stores SRAM
/// as host-order words (`mem[(addr + i) ^ 3]`, `mupen64plus-core`
/// `src/device/cart/sram.c` at `eb403312`), so the cartridge word
/// `0x00000029` is the file bytes `29 00 00 00`. The combined `.srm` keeps
/// the same words at `0x20800` (Mupen64Plus-Next `libretro_memory.h`).
/// Project64 stores the same order (`Project64-core` `SaveType/Sram.cpp`
/// at `0cb25d11`), but writes only what the game wrote, here one word.
#[test]
fn migrated_sram_progress_continues_in_a_cold_run() {
    let scratch = Scratch::new("migrate-sram");
    let rom = scratch.file("counter.z64", &sram_counter_image());
    let mut sra = vec![0xff; SRAM_BYTES];
    sra[..4].copy_from_slice(&[0x29, 0, 0, 0]);
    let mut srm = vec![0xff; 0x4_8800];
    srm[0x2_0800..][..SRAM_BYTES].copy_from_slice(&sra);
    let sources = [
        ("mupen64plus", scratch.file("Counter.sra", &sra)),
        ("combined", scratch.file("Counter.srm", &srm)),
        ("project64", scratch.file("Project64.sra", &sra[..4])),
    ];
    for (profile, source) in sources {
        let original = std::fs::read(&source).unwrap();
        let save = scratch.0.join(format!("{profile}.sav"));
        let output = pinch64(&[
            "cartridge",
            "migrate-save",
            "--profile",
            profile,
            "--image",
            rom.to_str().unwrap(),
            "--save-out",
            save.to_str().unwrap(),
            "--format",
            "json",
            source.to_str().unwrap(),
        ]);
        assert!(output.status.success(), "{profile}: {output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["image"]["board"], "SRAM 32768 bytes");
        assert_eq!(report["image"]["mismatch"], Value::Null);
        let ends_early = report["uncertainties"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note.as_str().unwrap().contains("missing bytes as erased"));
        assert_eq!(ends_early, profile == "project64", "{report}");
        assert_eq!(report["written"][0]["sha256"], sha256_hex(&sram_with(0x29)));
        assert_eq!(std::fs::read(&save).unwrap(), sram_with(0x29));
        assert_eq!(
            std::fs::read(&source).unwrap(),
            original,
            "source untouched"
        );

        let after = scratch.0.join(format!("{profile}-after.sav"));
        let (output, run) = run_json(
            &rom,
            &[
                "--fields",
                "16",
                "--until-memory",
                "0xc00:0000002a",
                "--save",
                save.to_str().unwrap(),
                "--save-out",
                after.to_str().unwrap(),
            ],
        );
        assert!(output.status.success(), "{run}");
        assert_eq!(run["memory_objective"]["status"], "matched");
        assert_eq!(std::fs::read(&after).unwrap(), sram_with(0x2a));

        // Writing the progress back changes only the SRAM words, in the
        // source's word order. The unchanged save returns the source, which
        // fills the board if it ended early.
        let extension = source.extension().unwrap().to_str().unwrap();
        for (save, word) in [(&save, 0x29), (&after, 0x2a)] {
            let back = scratch.0.join(format!("{profile}-{word:x}.{extension}"));
            let output = pinch64(&[
                "cartridge",
                "migrate-save",
                "--profile",
                profile,
                "--image",
                rom.to_str().unwrap(),
                "--with-save",
                save.to_str().unwrap(),
                "--write-back",
                back.to_str().unwrap(),
                source.to_str().unwrap(),
            ]);
            assert!(output.status.success(), "{output:?}");
            let mut expected = original.clone();
            expected.resize(expected.len().max(SRAM_BYTES), 0xff);
            let offset = if profile == "combined" { 0x2_0800 } else { 0 };
            expected[offset] = word;
            assert_eq!(
                std::fs::read(&back).unwrap(),
                expected,
                "{profile} {word:x}"
            );
        }
        assert_eq!(std::fs::read(&source).unwrap(), original);
    }
}

/// Nothing is written for a board the file does not hold, an extension
/// the profile never writes, or an existing destination.
#[test]
fn migrate_save_refuses_mismatches_without_writing() {
    let scratch = Scratch::new("migrate-refusals");
    let rom = scratch.file("counter.z64", &sram_counter_image());
    let eep = scratch.file("Counter.eep", &[0xff; 0x200]);
    let save = scratch.0.join("out.sav");
    let migrate = |profile: &str, source: &Path, save: &Path| {
        pinch64(&[
            "cartridge",
            "migrate-save",
            "--profile",
            profile,
            "--image",
            rom.to_str().unwrap(),
            "--save-out",
            save.to_str().unwrap(),
            source.to_str().unwrap(),
        ])
    };

    let output = migrate("mupen64plus", &eep, &save);
    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("the file holds EEPROM but the game saves to SRAM"),
        "{stdout}"
    );
    assert!(!save.exists());

    let renamed = scratch.file("Counter.sav", &[0xff; SRAM_BYTES]);
    let output = migrate("mupen64plus", &renamed, &save);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("not named .sav"));
    assert!(!save.exists());

    let sra = scratch.file("Counter.sra", &[0xff; SRAM_BYTES]);
    let existing = scratch.file("existing.sav", b"keep");
    let output = migrate("mupen64plus", &sra, &existing);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(std::fs::read(&existing).unwrap(), b"keep");

    // Paks need no image. Each one is copied bytewise from its slot.
    let mut cards = vec![0; 4 * 0x8000];
    cards[0x8000..0x1_0000].fill(0x5a);
    let paks = scratch.file("Counter.mpk", &cards);
    let card = scratch.0.join("card-2.mpk");
    let output = pinch64(&[
        "cartridge",
        "migrate-save",
        "--profile",
        "mupen64plus",
        "--format",
        "json",
        "--pak-out",
        &format!("2={}", card.display()),
        paks.to_str().unwrap(),
    ]);
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(output.status.success(), "{report}");
    assert_eq!(report["controller_paks"].as_array().unwrap().len(), 4);
    assert_eq!(report["controller_paks"][0]["directory"], "blank");
    assert_eq!(report["controller_paks"][1]["directory"], "unrecognized");
    assert_eq!(report["written"][0]["what"], "Controller Pak 2");
    assert_eq!(std::fs::read(&card).unwrap(), cards[0x8000..0x1_0000]);

    // A card written back replaces only its own slot.
    let edited = scratch.file("card-3.mpk", &[0x33; 0x8000]);
    let back = scratch.0.join("Back.mpk");
    let output = pinch64(&[
        "cartridge",
        "migrate-save",
        "--profile",
        "mupen64plus",
        "--with-pak",
        &format!("3={}", edited.display()),
        "--write-back",
        back.to_str().unwrap(),
        paks.to_str().unwrap(),
    ]);
    assert!(output.status.success(), "{output:?}");
    let mut expected = cards.clone();
    expected[0x1_0000..0x1_8000].fill(0x33);
    assert_eq!(std::fs::read(&back).unwrap(), expected);

    // A Project64 .mpk is one card, whichever controller its name gives.
    let one = scratch.file("COUNTER_Cont_2.mpk", &cards[0x8000..0x1_0000]);
    for (port, written) in [(1, true), (2, false)] {
        let card = scratch.0.join(format!("pj64-{port}.mpk"));
        let output = pinch64(&[
            "cartridge",
            "migrate-save",
            "--profile",
            "project64",
            "--format",
            "json",
            "--pak-out",
            &format!("{port}={}", card.display()),
            one.to_str().unwrap(),
        ]);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.success(), written, "{report}");
        assert_eq!(report["controller_paks"].as_array().unwrap().len(), 1);
        assert_eq!(card.exists(), written);
    }

    // A save that does not fill the board, or a board the file lacks,
    // writes nothing.
    let short = scratch.file("short.sav", &[0; 0x200]);
    let full = scratch.file("full.sav", &[0; SRAM_BYTES]);
    let back = scratch.0.join("Back.sra");
    for (save, source) in [(&short, &sra), (&full, &eep)] {
        let output = pinch64(&[
            "cartridge",
            "migrate-save",
            "--profile",
            "mupen64plus",
            "--image",
            rom.to_str().unwrap(),
            "--with-save",
            save.to_str().unwrap(),
            "--write-back",
            back.to_str().unwrap(),
            source.to_str().unwrap(),
        ]);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(!back.exists());
    }
}

#[test]
fn cheats_reach_the_value_a_program_keeps_in_a_dirty_cache_line() {
    let scratch = Scratch::new("cheats");
    // The program stores 3 at 0x8000_3000 (cached), so the word lives in a
    // dirty data-cache line over zeroed RDRAM. It then copies the cached
    // word to uncached 0xA000_3100 forever, so RDRAM at 0x3100 shows what
    // the program reads.
    let code = [
        video(),
        vec![
            0x3c08_8000, // lui t0, 0x8000
            0x3508_3000, // ori t0, t0, 0x3000
            0x3c0a_a000, // lui t2, 0xa000
            0x354a_3100, // ori t2, t2, 0x3100
            0x2409_0003, // addiu t1, zero, 3
            0xad09_0000, // sw t1, 0(t0)
            0x8d0b_0000, // loop: lw t3, 0(t0)
            0xad4b_0000, // sw t3, 0(t2)
            0x1000_fffd, // beq zero, zero, loop
            0,
        ],
    ]
    .concat();
    let rom = scratch.file("lives.z64", &image(&code, &[]));
    let word = |value: u8| sha256_hex(&[0, 0, 0, value]);
    let run = |name: &str, cheats: &str| {
        let file = scratch.file(name, cheats.as_bytes());
        let (output, json) = run_json(
            &rom,
            &[
                "--fields",
                "3",
                "--cheats",
                file.to_str().unwrap(),
                "--memory",
                "0x3100:4",
                "--memory",
                "0x3000:4",
            ],
        );
        assert!(output.status.success(), "{json}");
        assert_eq!(json["cheats"]["sha256"], sha256_hex(cheats.as_bytes()));
        let seen = json["memory"][0]["sha256"].as_str().unwrap().to_owned();
        let rdram = json["memory"][1]["sha256"].as_str().unwrap().to_owned();
        (json["cheats"].clone(), seen, rdram)
    };
    // Without a cheat, the program reads its own 3 and RDRAM stays stale.
    let (report, seen, rdram) = run("none.cht", "# nothing\n");
    assert_eq!(report["codes"], 0);
    assert_eq!(report["stores"], 0);
    assert_eq!(report["skipped"], 0);
    assert_eq!((seen, rdram), (word(3), word(0)));
    // A cached store reaches the line the program reads. Codes apply only
    // while the VI is enabled: the program enables it during request 0,
    // so they apply before requests 1 and 2.
    let (report, seen, rdram) = run("cached.cht", "80003003 0063\n");
    assert_eq!(report["codes"], 1);
    assert_eq!(report["stores"], 2);
    assert_eq!(report["skipped"], 0);
    assert_eq!((seen, rdram), (word(0x63), word(0)));
    // The text report names the file and what it did.
    let text = scratch.file("text.cht", b"80003003 0063\n");
    let output = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "3",
        "--cheats",
        text.to_str().unwrap(),
        rom.to_str().unwrap(),
    ]);
    assert!(output.status.success(), "{output:?}");
    let expected = format!(
        "Cheats 1 codes SHA-256 {} stores 2 skipped 0",
        sha256_hex(b"80003003 0063\n")
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains(&expected));
    // An uncached store reaches RDRAM only; the program keeps its line.
    let (_, seen, rdram) = run("uncached.cht", "A0003003 0063\n");
    assert_eq!((seen, rdram), (word(3), word(0x63)));
    // A conditional reads what the program would: 3 matches once, then the
    // store has changed it; 4 never matches.
    let (report, seen, _) = run("once.cht", "D0003003 0003\n80003003 0063\n");
    assert_eq!(report["stores"], 1);
    assert_eq!(seen, word(0x63));
    let (report, seen, _) = run("never.cht", "D0003003 0004\n80003003 0063\n");
    assert_eq!(report["stores"], 0);
    assert_eq!(seen, word(3));
    // A boot-time code stores once, when codes start before request 1,
    // and the program keeps the value.
    let (report, seen, _) = run("boot.cht", "F0003003 0063\n");
    assert_eq!(report["codes"], 1);
    assert_eq!(report["stores"], 1);
    assert_eq!(seen, word(0x63));

    // A file with an unsupported code or an address beyond installed RDRAM
    // is refused before boot.
    for (name, text) in [
        ("button.cht", "D8003000 0001\n80003000 0001\n"),
        ("high.cht", "80400000 0001\n"),
    ] {
        let file = scratch.file(name, text.as_bytes());
        let output = assert_startup_error(
            &rom,
            &["--fields", "1", "--cheats", file.to_str().unwrap()],
            "input",
        );
        assert!(String::from_utf8_lossy(&output.stderr).contains("--cheats"));
    }
    let high = scratch.file("high-8.cht", b"80400000 0001\n");
    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "1",
            "--expansion-pak",
            "--cheats",
            high.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{json}");
    // A file that names its cartridges runs only on one of them.
    let rom_sha256 = sha256_hex(&std::fs::read(&rom).unwrap());
    let (report, seen, _) = run(
        "named.cht",
        &format!("cartridge NZZE 00\ncartridge sha256 {rom_sha256}\n80003003 0063\n"),
    );
    assert_eq!(report["stores"], 2);
    assert_eq!(seen, word(0x63));
    let other = scratch.file("other.cht", b"cartridge NZZE 00\n80003003 0063\n");
    let output = assert_startup_error(
        &rom,
        &["--fields", "1", "--cheats", other.to_str().unwrap()],
        "input",
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("the codes are for cartridge NZZE 00, but this cartridge is")
            && stderr.contains(&rom_sha256),
        "{stderr}"
    );
    // A movie records the codes and its replay applies them. Comments,
    // blank lines and extra spaces do not reach the movie.
    let cached = scratch.file("movie.cht", b"# lives\n\n80003003  0063\n");
    let movie = scratch.0.join("cheat.movie");
    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "3",
            "--cheats",
            cached.to_str().unwrap(),
            "--movie-out",
            movie.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{json}");
    assert_eq!(json["movie_out"]["written"], true, "{json}");
    let text = std::fs::read_to_string(&movie).unwrap();
    assert!(
        text.contains("\nend 3\ncheat 80003003 0063\ntrace\n"),
        "{text}"
    );
    let replay = |movie: &std::path::Path| {
        run_json(
            &rom,
            &["--movie", movie.to_str().unwrap(), "--memory", "0x3100:4"],
        )
    };
    let (output, json) = replay(&movie);
    assert!(output.status.success(), "{json}");
    assert_eq!(json["movie"]["result"], "complete", "{json}");
    assert_eq!(json["movie"]["matched"], 3, "{json}");
    assert_eq!(json["cheats"]["codes"], 1, "{json}");
    assert_eq!(json["cheats"]["stores"], 2, "{json}");
    assert_eq!(json["cheats"]["sha256"], sha256_hex(b"80003003 0063\n"));
    assert_eq!(json["memory"][0]["sha256"], word(0x63), "{json}");
    // A trace binds no cheats, as it binds no input: verifying the movie's
    // rows needs the same cheat file again.
    let trace = scratch.file(
        "cheat.trace",
        text.split("\ntrace\n").nth(1).unwrap().as_bytes(),
    );
    let verify = |cheats: Option<&std::path::Path>| {
        let mut args = vec!["--fields", "3", "--verify-trace", trace.to_str().unwrap()];
        if let Some(cheats) = cheats {
            args.extend(["--cheats", cheats.to_str().unwrap()]);
        }
        run_json(&rom, &args)
    };
    let (output, json) = verify(Some(&cached));
    assert!(output.status.success(), "{json}");
    assert_eq!(json["verify_trace"]["result"], "complete", "{json}");
    let (output, json) = verify(None);
    assert!(!output.status.success(), "{json}");
    assert_eq!(json["verify_trace"]["divergence"]["request"], 1, "{json}");
    // A snapshot keeps the active cheats, so a run restores its own
    // checkpoint and goes on applying them.
    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "3",
            "--cheats",
            cached.to_str().unwrap(),
            "--roundtrip-after",
            "1",
            "--memory",
            "0x3100:4",
        ],
    );
    assert!(output.status.success(), "{json}");
    assert_eq!(json["cheats"]["stores"], 2, "{json}");
    assert_eq!(json["memory"][0]["sha256"], word(0x63), "{json}");
    // Without its cheat line the replay runs another game from request 1,
    // where the codes first applied.
    let bare = scratch.file(
        "bare.movie",
        text.replace("cheat 80003003 0063\n", "").as_bytes(),
    );
    let (output, json) = replay(&bare);
    assert!(!output.status.success(), "{json}");
    assert_eq!(json["movie"]["result"], "diverged", "{json}");
    assert_eq!(json["movie"]["divergence"]["request"], 1, "{json}");
    assert!(json["cheats"].is_null(), "{json}");
    // A movie's code that the start line's RDRAM cannot hold is refused
    // before boot, and the replay refuses another cheat file.
    let high_movie = scratch.file(
        "high.movie",
        text.replace("cheat 80003003 0063", "cheat 80400000 0001")
            .as_bytes(),
    );
    let output = assert_startup_error(&rom, &["--movie", high_movie.to_str().unwrap()], "input");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("the `cheat` lines"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let conflict = pinch64(&[
        "cartridge",
        "run",
        "--movie",
        movie.to_str().unwrap(),
        "--cheats",
        cached.to_str().unwrap(),
        rom.to_str().unwrap(),
    ]);
    assert_eq!(conflict.status.code(), Some(2));
    // Code-record files do not record cheats.
    let conflict = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "1",
        "--cheats",
        high.to_str().unwrap(),
        "--code-verify",
        high.to_str().unwrap(),
        rom.to_str().unwrap(),
    ]);
    assert_eq!(conflict.status.code(), Some(2));
    // A button code stores only at the requests where the script holds the
    // GameShark button. Codes start before request 1, so a press at 0 does
    // nothing, and one at 2 stores once.
    let button = scratch.file("button-code.cht", b"88003003 0063\n");
    let pressed = |presses: &[&str], movie: Option<&std::path::Path>| {
        let mut args = vec![
            "--fields",
            "3",
            "--cheats",
            button.to_str().unwrap(),
            "--memory",
            "0x3100:4",
        ];
        for press in presses {
            args.extend(["--gameshark-press", press]);
        }
        if let Some(movie) = movie {
            args.extend(["--movie-out", movie.to_str().unwrap()]);
        }
        let (output, json) = run_json(&rom, &args);
        assert!(output.status.success(), "{json}");
        json
    };
    let json = pressed(&[], None);
    assert_eq!(json["cheats"]["stores"], 0, "{json}");
    assert_eq!(json["memory"][0]["sha256"], word(3), "{json}");
    let json = pressed(&["0"], None);
    assert_eq!(json["cheats"]["stores"], 0, "{json}");
    let button_movie = scratch.0.join("button.movie");
    let json = pressed(&["2", "0", "2"], Some(&button_movie));
    assert_eq!(json["cheats"]["stores"], 1, "{json}");
    assert_eq!(json["memory"][0]["sha256"], word(0x63), "{json}");
    // The movie records each press the run covers once, in order, and its
    // replay holds the button at the same requests.
    let text = std::fs::read_to_string(&button_movie).unwrap();
    assert!(
        text.contains("\ncheat 88003003 0063\ngameshark 0\ngameshark 2\ntrace\n"),
        "{text}"
    );
    let (output, json) = replay(&button_movie);
    assert!(output.status.success(), "{json}");
    assert_eq!(json["movie"]["result"], "complete", "{json}");
    assert_eq!(json["cheats"]["stores"], 1, "{json}");
    assert_eq!(json["memory"][0]["sha256"], word(0x63), "{json}");
    // Without its press the replay diverges at the request it stored in.
    let unpressed = scratch.file(
        "unpressed.movie",
        text.replace("gameshark 2\n", "").as_bytes(),
    );
    let (output, json) = replay(&unpressed);
    assert!(!output.status.success(), "{json}");
    assert_eq!(json["movie"]["divergence"]["request"], 2, "{json}");
    // A press beyond the run is refused, as for the other per-request
    // options.
    let output = assert_startup_error(
        &rom,
        &[
            "--fields",
            "3",
            "--cheats",
            button.to_str().unwrap(),
            "--gameshark-press",
            "3",
        ],
        "input",
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("--gameshark-press"));
    // A press needs a cheat file, and the replay takes its presses from
    // the movie alone.
    let conflict = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "1",
        "--gameshark-press",
        "0",
        rom.to_str().unwrap(),
    ]);
    assert_eq!(conflict.status.code(), Some(2));
    let conflict = pinch64(&[
        "cartridge",
        "run",
        "--movie",
        button_movie.to_str().unwrap(),
        "--gameshark-press",
        "1",
        rom.to_str().unwrap(),
    ]);
    assert_eq!(conflict.status.code(), Some(2));
}

/// A BPS patch, built by the public format specification, that copies
/// `source` but replaces the byte at `at` with `value`.
fn bps_replacing(source: &[u8], at: usize, value: u8) -> Vec<u8> {
    fn number(mut value: u64, out: &mut Vec<u8>) {
        loop {
            let low = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                out.push(0x80 | low);
                return;
            }
            out.push(low);
            value -= 1;
        }
    }
    let mut target = source.to_vec();
    target[at] = value;
    let mut bytes = b"BPS1".to_vec();
    number(source.len() as u64, &mut bytes);
    number(target.len() as u64, &mut bytes);
    number(0, &mut bytes);
    // SourceRead (action 0) up to the byte, TargetRead it, SourceCopy the
    // rest.
    number((at as u64 - 1) << 2, &mut bytes);
    number(1, &mut bytes);
    bytes.push(value);
    number(((source.len() - at - 1) as u64 - 1) << 2 | 2, &mut bytes);
    number((at as u64 + 1) << 1, &mut bytes);
    bytes.extend_from_slice(&crc32fast::hash(source).to_le_bytes());
    bytes.extend_from_slice(&crc32fast::hash(&target).to_le_bytes());
    let crc = crc32fast::hash(&bytes);
    bytes.extend_from_slice(&crc.to_le_bytes());
    bytes
}

#[test]
fn a_bps_patch_changes_the_image_that_boots_and_its_identity() {
    let scratch = Scratch::new("patch");
    // The program stores 3 to uncached RDRAM at 0x3100 and stops.
    let code = [
        video(),
        vec![
            0x3c0a_a000, // lui t2, 0xa000
            0x354a_3100, // ori t2, t2, 0x3100
            0x2409_0003, // addiu t1, zero, 3
            0xad49_0000, // loop: sw t1, 0(t2)
            0x1000_fffe, // beq zero, zero, loop
            0,
        ],
    ]
    .concat();
    let original = image(&code, &[]);
    let rom = scratch.file("plain.z64", &original);
    let at = original
        .windows(4)
        .position(|word| word == [0x24, 0x09, 0x00, 0x03])
        .unwrap()
        + 3;
    let patch = bps_replacing(&original, at, 0x63);
    let patch_file = scratch.file("lives.bps", &patch);
    let mut patched = original.clone();
    patched[at] = 0x63;
    let word = |value: u8| sha256_hex(&[0, 0, 0, value]);
    let run = |rom: &Path, patches: &[&Path]| {
        let mut args = vec!["--fields", "2", "--memory", "0x3100:4"];
        for patch in patches {
            args.extend(["--patch", patch.to_str().unwrap()]);
        }
        run_json(rom, &args)
    };
    let (output, json) = run(&rom, &[]);
    assert!(output.status.success(), "{json}");
    assert_eq!(json["memory"][0]["sha256"], word(3), "{json}");
    assert!(json["patches"].is_null());
    // Patched, the program stores 0x63, and the run's identity is the
    // patched image's; the report names the original and the patch.
    let (output, json) = run(&rom, &[&patch_file]);
    assert!(output.status.success(), "{json}");
    assert_eq!(json["memory"][0]["sha256"], word(0x63), "{json}");
    assert_eq!(json["cartridge_sha256"], sha256_hex(&patched));
    assert_eq!(json["patches"]["original_sha256"], sha256_hex(&original));
    assert_eq!(json["patches"]["applied"][0]["sha256"], sha256_hex(&patch));
    assert_eq!(json["patches"]["applied"][0]["source"], "as_given");
    // A byte-swapped dump of the same image takes the same patch through
    // its canonical order and boots the same patched image.
    let mut swapped = original.clone();
    for pair in swapped.as_chunks_mut::<2>().0 {
        pair.swap(0, 1);
    }
    let v64 = scratch.file("plain.v64", &swapped);
    let (output, json) = run(&v64, &[&patch_file]);
    assert!(output.status.success(), "{json}");
    assert_eq!(json["cartridge_sha256"], sha256_hex(&patched));
    assert_eq!(json["patches"]["applied"][0]["source"], "canonical");
    // Patches apply in order: a second patch made for the first's result
    // applies after it, and in the other order the first one is refused.
    let second = scratch.file("more.bps", &bps_replacing(&patched, at, 0x44));
    let (output, json) = run(&rom, &[&patch_file, &second]);
    assert!(output.status.success(), "{json}");
    assert_eq!(json["memory"][0]["sha256"], word(0x44), "{json}");
    let output = assert_startup_error(
        &rom,
        &[
            "--fields",
            "1",
            "--patch",
            second.to_str().unwrap(),
            "--patch",
            patch_file.to_str().unwrap(),
        ],
        "input",
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("it was made for another image"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // A damaged patch is refused, and neither file changes.
    let mut damaged = patch.clone();
    damaged[8] ^= 1;
    let damaged = scratch.file("damaged.bps", &damaged);
    let output = assert_startup_error(
        &rom,
        &["--fields", "1", "--patch", damaged.to_str().unwrap()],
        "input",
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("damaged"));
    // A patch whose result is no cartridge image is refused as the patched
    // image, not as the file.
    let broken = scratch.file("broken.bps", &bps_replacing(&original, 1, 0x00));
    let output = assert_startup_error(
        &rom,
        &["--fields", "1", "--patch", broken.to_str().unwrap()],
        "input",
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("the patched image") && !stderr.contains("plain.z64"),
        "{stderr}"
    );
    // An output path that names a patch is refused before anything runs.
    let movie_over_patch = assert_startup_error(
        &rom,
        &[
            "--fields",
            "1",
            "--patch",
            patch_file.to_str().unwrap(),
            "--movie-out",
            patch_file.to_str().unwrap(),
        ],
        "output_paths",
    );
    assert!(String::from_utf8_lossy(&movie_over_patch.stderr).contains("--patch"));
    assert_eq!(std::fs::read(&rom).unwrap(), original);
    assert_eq!(std::fs::read(&patch_file).unwrap(), patch);
    // A movie of the patched run binds the patched image: its replay needs
    // the patch again.
    let movie = scratch.0.join("patched.movie");
    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "2",
            "--patch",
            patch_file.to_str().unwrap(),
            "--movie-out",
            movie.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{json}");
    let (output, json) = run_json(
        &rom,
        &[
            "--movie",
            movie.to_str().unwrap(),
            "--patch",
            patch_file.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{json}");
    assert_eq!(json["movie"]["result"], "complete", "{json}");
    let (output, json) = run_json(&rom, &["--movie", movie.to_str().unwrap()]);
    assert!(!output.status.success(), "{json}");
}

#[test]
fn a_mouse_reports_scripted_motion_once_per_read() {
    let scratch = Scratch::new("mouse");
    let rom = scratch.file("poll.z64", &controller_image());
    // Port 1 holds the mouse: A and motion (5, -3), then B and no motion,
    // then (100, 100). A script entry holds until the next, so each request
    // moves the mouse again.
    let input = scratch.file(
        "mouse.script",
        b"0 0x8000 5 -3\n0 port 3 0x1000 7 7\n1 0x4000 0 0\n2 0x0000 100 100\n",
    );
    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "4",
            "--mouse",
            "1",
            "--input",
            input.to_str().unwrap(),
            "--controller-polls",
        ],
    );
    assert!(output.status.success(), "{json}");
    assert_eq!(json["mouse"]["port"], 1, "{json}");
    let polls = |request: usize| json["fields"][request]["polls"][0].clone();
    // The guest polls many times a request: the first read of a request
    // takes its motion, and later reads see none.
    for (request, buttons, motion) in [
        (0, 0x80, [5, 0xfd]),
        (1, 0x40, [0, 0]),
        (2, 0x00, [100, 100]),
        (3, 0x00, [100, 100]),
    ] {
        let port = polls(request);
        assert!(port["count"].as_u64().unwrap() > 1, "{json}");
        assert_eq!(
            port["first"]["bytes"],
            serde_json::json!([buttons, 0, motion[0], motion[1]]),
            "{json}"
        );
        assert_eq!(
            port["bytes"],
            serde_json::json!([buttons, 0, 0, 0]),
            "{json}"
        );
    }
    // Port 3's controller still reads its own scripted stick.
    assert_eq!(
        json["fields"][0]["polls"][2]["bytes"],
        serde_json::json!([0x10, 0, 7, 7])
    );

    // Poll input expects controllers only.
    let output = pinch64(&[
        "cartridge",
        "run",
        "--mouse",
        "1",
        "--poll-input",
        input.to_str().unwrap(),
        rom.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(2));

    // The mouse has no Pak slot.
    let output = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "1",
        "--mouse",
        "1",
        "--rumble-pak",
        rom.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("--mouse port 1, which must be free"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    // A movie names the mouse's port, and its script holds the mouse's
    // input, so a replay needs no --mouse and matches every request.
    let movie = scratch.0.join("mouse.movie");
    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "4",
            "--mouse",
            "1",
            "--input",
            input.to_str().unwrap(),
            "--movie-out",
            movie.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{json}");
    let text = std::fs::read_to_string(&movie).unwrap();
    assert!(text.contains("\n0 0x8000 5 -3\n"), "{text}");
    assert!(text.contains("\nend 4\nmouse 1\ntrace\n"), "{text}");
    let (output, replay) = run_json(&rom, &["--movie", movie.to_str().unwrap()]);
    assert!(output.status.success(), "{replay}");
    assert_eq!(replay["movie"]["result"], "complete", "{replay}");
    assert_eq!(replay["mouse"]["port"], 1, "{replay}");
    // Without the line, port 1 is a controller and the run differs.
    let plain = scratch.file("plain.movie", text.replace("mouse 1\n", "").as_bytes());
    let (_, replay) = run_json(&rom, &["--movie", plain.to_str().unwrap()]);
    assert_eq!(replay["movie"]["result"], "diverged", "{replay}");
    // A Pak option on the movie's mouse port is refused.
    let output = pinch64(&[
        "cartridge",
        "run",
        "--rumble-pak",
        "--movie",
        movie.to_str().unwrap(),
        rom.to_str().unwrap(),
    ]);
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("the movie's `mouse` line names port 1, which must be free"),
        "{output:?}"
    );
    // The movie supplies the mouse, so --mouse is refused beside it.
    let output = pinch64(&[
        "cartridge",
        "run",
        "--mouse",
        "1",
        "--movie",
        movie.to_str().unwrap(),
        rom.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(2));
}

/// Read block 0xc000 (address CRC 0x1b) on port 1 once, after a status
/// query on every port reports the insertion.
fn bio_sensor_image() -> Vec<u8> {
    let frames = [pak_frame(1, &[0x02, 0xc0, 0x1b], 33)];
    let mut code = vec![0x3c08_a000]; // t0 = uncached RDRAM
    for (offset, word) in [
        (0, 0x0103_0000),
        (4, 0x0000_0103),
        (8, 0x0000_0000),
        (12, 0x0103_0000),
        (16, 0x0000_0103),
        (20, 0x0000_0000),
        (24, 0xfe00_0000),
        (60, 1),
    ] {
        code.extend(store(PAK_STATUS_FRAME + offset, word));
    }
    code.extend(joybus_exchange(PAK_STATUS_FRAME, PAK_REPLIES));
    code.extend(joybus_exchange(RDP_LIST, PAK_REPLIES));
    code.extend(video());
    code.extend(IDLE);
    let words: Vec<u32> = frames
        .as_flattened()
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(u32::from_be_bytes)
        .collect();
    image(&code, &words)
}

#[test]
fn a_bio_sensor_answers_its_pulse_block_and_is_reported() {
    let scratch = Scratch::new("bio-sensor");
    let rom = scratch.file("bio.z64", &bio_sensor_image());
    // The data follows the packet's TX, RX, command and two address bytes.
    let data = format!("{:#x}:33", PAK_REPLIES + 5);
    // Zero beats per minute rests: every byte 0x03, then their CRC.
    let (output, report) = run_json(
        &rom,
        &[
            "--fields",
            "1",
            "--bio-sensor",
            "1=0",
            "--bio-sensor",
            "3=72",
            "--memory",
            &data,
        ],
    );
    assert!(output.status.success(), "{report}");
    let mut expected = vec![0x03; 32];
    // The Joybus data CRC (polynomial 0x85) of 32 0x03 bytes.
    expected.push(0xb8);
    assert_eq!(
        report["memory"][0]["sha256"],
        sha256_hex(&expected).as_str()
    );
    assert_eq!(
        report["paks"],
        serde_json::json!([
            {"kind": "bio_sensor", "beats_per_minute": 0},
            null,
            {"kind": "bio_sensor", "beats_per_minute": 72},
            null,
        ])
    );
    // A movie names each sensor and its rate, and a replay fits them.
    let rom_path = rom.to_str().unwrap();
    let movie = scratch.0.join("bio.movie");
    let output = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "1",
        "--bio-sensor",
        "1=0",
        "--bio-sensor",
        "3=72",
        "--movie-out",
        movie.to_str().unwrap(),
        rom_path,
    ]);
    assert!(output.status.success(), "{output:?}");
    let text = std::fs::read_to_string(&movie).unwrap();
    assert!(
        text.contains("\nend 1\nbio-sensor 1 0\nbio-sensor 3 72\ntrace\n"),
        "{text}"
    );
    let (output, replay) = run_json(&rom, &["--movie", movie.to_str().unwrap()]);
    assert!(output.status.success(), "{replay}");
    assert_eq!(replay["movie"]["result"], "complete", "{replay}");
    assert_eq!(replay["paks"], report["paks"], "{replay}");
    let (output, _) = run_json(&rom, &["--movie", movie.to_str().unwrap(), "--no-pak"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--no-pak conflicts"));
    // Another rate on port 1 beats in the read block, so the run differs.
    let other = scratch.file(
        "other.movie",
        text.replace("bio-sensor 1 0\n", "bio-sensor 1 150\n")
            .as_bytes(),
    );
    let (_, replay) = run_json(&rom, &["--movie", other.to_str().unwrap()]);
    assert_eq!(replay["movie"]["result"], "diverged", "{replay}");
    // The movie fits the sensors, so a Pak option on their port is refused.
    let output = pinch64(&[
        "cartridge",
        "run",
        "--rumble-pak",
        "--movie",
        movie.to_str().unwrap(),
        rom_path,
    ]);
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("port 1 holds the movie's Bio Sensor, but the options put a Pak there"),
        "{output:?}"
    );
    // One Pak a port, ports 1–4 and whole rates; options are refused
    // beside a movie, which fits the sensors itself.
    for (extra, reason) in [
        (
            ["--bio-sensor", "1=60", "--rumble-pak"].as_slice(),
            "more than one Pak for port 1",
        ),
        (&["--bio-sensor", "5=60"], "a port from 1 to 4"),
        (
            &["--bio-sensor", "1=fast"],
            "a whole number of beats per minute",
        ),
        (
            &["--bio-sensor", "1=60", "--movie", movie.to_str().unwrap()],
            "cannot be used with",
        ),
    ] {
        let output =
            pinch64(&[&["cartridge", "run", "--fields", "1"], extra, &[rom_path]].concat());
        assert!(!output.status.success(), "{extra:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(reason), "{extra:?}: {stderr}");
    }
    // A script that declares a start describes a console without it.
    let script = format!(
        "program {}\nstart boot\n0 0x0000 0 0\nend 1\n",
        sha256_hex(&bio_sensor_image())
    );
    let input = scratch.file("bio.script", script.as_bytes());
    let output = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "1",
        "--bio-sensor",
        "1=60",
        "--input",
        input.to_str().unwrap(),
        rom_path,
    ]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("omit --bio-sensor"), "{stderr}");
    // Text output names the sensor.
    let text = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "1",
        "--bio-sensor",
        "2=80",
        rom_path,
    ]);
    assert!(
        String::from_utf8_lossy(&text.stdout).contains("Port 2 Bio Sensor at 80 beats per minute"),
        "{text:?}"
    );
}

// libdragon `joybus_accessory_calculate_addr_checksum`.
fn pak_address(address: u16) -> [u8; 2] {
    const XOR: [u16; 16] = [
        0x00, 0x00, 0x00, 0x00, 0x00, 0x15, 0x1f, 0x0b, 0x16, 0x19, 0x07, 0x0e, 0x1c, 0x0d, 0x1a,
        0x01,
    ];
    let checksum = (5..16)
        .filter(|bit| address >> bit & 1 != 0)
        .fold(0, |checksum, bit| checksum ^ XOR[bit]);
    (address & !0x1f | checksum & 0x1f).to_be_bytes()
}

/// A ROM-only Game Boy cartridge (type 0x09, ROM+RAM+BATTERY) with 32 KiB
/// of ROM and 8 KiB of RAM, which needs no MBC enable.
fn game_boy_rom() -> Vec<u8> {
    let mut rom = vec![0; 0x8000];
    rom[0x134..0x13f].copy_from_slice(b"PINCH64TEST");
    rom[0x147] = 0x09;
    rom[0x149] = 0x02;
    rom
}

/// Query port 1's status, which reports the insertion and readies the Pak.
/// Then, following libdragon's `tpak.h`, power the Transfer Pak on (0x84 at
/// 0x8000), turn access mode on (1 at 0xB000), select bank 2 (0xA000),
/// which maps Game Boy A000 (cartridge RAM) at 0xE000, and write 32 bytes
/// of 0x5A there.
fn transfer_pak_image() -> Vec<u8> {
    let frames: Vec<[u8; 64]> = [(0x8000, 0x84), (0xb000, 1), (0xa000, 2), (0xe000, 0x5a)]
        .into_iter()
        .map(|(address, value)| {
            let mut command = vec![0x03];
            command.extend(pak_address(address));
            command.extend([value; 32]);
            pak_frame(1, &command, 1)
        })
        .collect();
    let mut code = vec![0x3c08_a000]; // t0 = uncached RDRAM
    for (offset, word) in [(0, 0x0103_0000), (4, 0x0000_fe00), (60, 1)] {
        code.extend(store(PAK_STATUS_FRAME + offset, word));
    }
    code.extend(joybus_exchange(PAK_STATUS_FRAME, PAK_REPLIES));
    for frame in 0..frames.len() as u32 {
        code.extend(joybus_exchange(RDP_LIST + 64 * frame, PAK_REPLIES));
    }
    code.extend(video());
    code.extend(IDLE);
    let words: Vec<u32> = frames
        .as_flattened()
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(u32::from_be_bytes)
        .collect();
    image(&code, &words)
}

#[test]
fn a_transfer_pak_cartridge_keeps_guest_writes_and_saves_them() {
    let scratch = Scratch::new("transfer-pak");
    let rom = scratch.file("tpak.z64", &transfer_pak_image());
    let game_boy = scratch.file("game.gb", &game_boy_rom());
    let game_boy_path = format!("1={}", game_boy.to_str().unwrap());
    let mut ram = vec![0; 0x2000];
    // Without a save, RAM starts at zero.
    let out = scratch.0.join("blank.sav");
    let out_path = format!("1={}", out.to_str().unwrap());
    let (output, report) = run_json(
        &rom,
        &[
            "--fields",
            "1",
            "--transfer-pak",
            &game_boy_path,
            "--game-boy-save-out",
            &out_path,
        ],
    );
    assert!(output.status.success(), "{report}");
    let initial = sha256_hex(&ram);
    ram[..32].fill(0x5a);
    assert!(std::fs::read(&out).unwrap() == ram, "{report}");
    assert_eq!(
        report["paks"],
        serde_json::json!([
            {
                "kind": "transfer_pak",
                "rom_sha256": sha256_hex(&game_boy_rom()),
                "initial_ram_sha256": initial,
                "final_ram_sha256": sha256_hex(&ram),
                "changed": true,
                "written": true,
            },
            null,
            null,
            null,
        ])
    );
    // A save seeds RAM, is never written, and the guest's bytes replace
    // only the block it wrote.
    let mut seeded = vec![0xa5; 0x2000];
    let save = scratch.file("seeded.sav", &seeded);
    let save_path = format!("1={}", save.to_str().unwrap());
    let out = scratch.0.join("seeded-out.sav");
    let out_path = format!("1={}", out.to_str().unwrap());
    let (output, report) = run_json(
        &rom,
        &[
            "--fields",
            "1",
            "--transfer-pak",
            &game_boy_path,
            "--game-boy-save",
            &save_path,
            "--game-boy-save-out",
            &out_path,
        ],
    );
    assert!(output.status.success(), "{report}");
    assert!(std::fs::read(&save).unwrap() == seeded);
    assert_eq!(
        report["paks"][0]["initial_ram_sha256"],
        sha256_hex(&seeded).as_str()
    );
    seeded[..32].fill(0x5a);
    assert!(std::fs::read(&out).unwrap() == seeded);
    assert_eq!(
        report["paks"][0]["final_ram_sha256"],
        sha256_hex(&seeded).as_str()
    );
    // The output is never replaced: a second run with the same file fails
    // and leaves it as it was.
    let (output, _) = run_json(
        &rom,
        &[
            "--fields",
            "1",
            "--transfer-pak",
            &game_boy_path,
            "--game-boy-save-out",
            &out_path,
        ],
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--game-boy-save-out") && stderr.contains("seeded-out.sav"),
        "{stderr}"
    );
    assert!(std::fs::read(&out).unwrap() == seeded);
    // Port 3 holds its own Pak, which this guest never touches, and an MBC3
    // timer's save keeps its 48-byte footer: five running registers, five
    // latched copies (32-bit little-endian each), then the 64-bit Unix time
    // of writing.
    let mut clock_rom = game_boy_rom();
    clock_rom[0x147] = 0x10; // MBC3+TIMER+RAM+BATTERY
    let clock_game = scratch.file("clock.gbc", &clock_rom);
    let mut clock_save = vec![0x3c; 0x2000];
    for _copy in 0..2 {
        for register in [12_u32, 34, 5, 0x67, 0] {
            clock_save.extend(register.to_le_bytes());
        }
    }
    clock_save.extend(1_000_000_000_u64.to_le_bytes());
    let clock_in = scratch.file("clock.sav", &clock_save);
    let clock_out = scratch.0.join("clock-out.sav");
    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let (output, report) = run_json(
        &rom,
        &[
            "--fields",
            "1",
            "--transfer-pak",
            &format!("3={}", clock_game.to_str().unwrap()),
            "--game-boy-save",
            &format!("3={}", clock_in.to_str().unwrap()),
            "--game-boy-save-out",
            &format!("3={}", clock_out.to_str().unwrap()),
        ],
    );
    let after = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    assert!(output.status.success(), "{report}");
    let ram = sha256_hex(&clock_save[..0x2000]);
    assert_eq!(
        report["paks"],
        serde_json::json!([
            null,
            null,
            {
                "kind": "transfer_pak",
                "rom_sha256": sha256_hex(&clock_rom),
                "initial_ram_sha256": ram,
                "final_ram_sha256": ram,
                "changed": false,
                "written": true,
            },
            null,
        ])
    );
    let written = std::fs::read(&clock_out).unwrap();
    assert_eq!(written.len(), 0x2000 + 48);
    // One field is far less than a second, so the registers are unchanged.
    assert!(written[..0x2000 + 40] == clock_save[..0x2000 + 40]);
    let time = u64::from_le_bytes(written[0x2000 + 40..].try_into().unwrap());
    assert!((before..=after).contains(&time), "{time}");
    // Text output names the cartridge.
    let rom_path = rom.to_str().unwrap();
    let text = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "1",
        "--transfer-pak",
        &game_boy_path,
        rom_path,
    ]);
    let stdout = String::from_utf8_lossy(&text.stdout);
    assert!(
        stdout.contains(&format!(
            "Port 1 Transfer Pak Game Boy ROM {}",
            sha256_hex(&game_boy_rom())
        )),
        "{text:?}"
    );
    // A save needs its Transfer Pak, one each per port, and one Pak a port;
    // a file that is not a cartridge and a save of the wrong length are
    // refused.
    let junk = scratch.file("junk.gb", &[0; 16]);
    let junk_path = format!("1={}", junk.to_str().unwrap());
    let short = scratch.file("short.sav", &[0; 100]);
    let short_path = format!("1={}", short.to_str().unwrap());
    let mut no_save_rom = game_boy_rom();
    no_save_rom[0x147] = 0x00; // ROM only
    no_save_rom[0x149] = 0x00;
    let no_save = scratch.file("plain.gb", &no_save_rom);
    let no_save_path = format!("1={}", no_save.to_str().unwrap());
    let pak_out = format!("1={}", scratch.0.join("card.pak").to_str().unwrap());
    let no_save_out = format!("1={}", scratch.0.join("plain.sav").to_str().unwrap());
    for (extra, reason) in [
        (
            ["--game-boy-save", save_path.as_str()].as_slice(),
            "--game-boy-save 1 needs a Game Boy cartridge: --transfer-pak 1=GB_ROM",
        ),
        (
            &[
                "--transfer-pak",
                &game_boy_path,
                "--game-boy-save",
                &save_path,
                "--game-boy-save",
                &save_path,
            ],
            "more than one --game-boy-save for port 1",
        ),
        (
            &["--transfer-pak", &game_boy_path, "--rumble-pak"],
            "more than one Pak for port 1",
        ),
        (
            &[
                "--transfer-pak",
                &game_boy_path,
                "--transfer-pak",
                &game_boy_path,
            ],
            "more than one Pak for port 1",
        ),
        (
            &["--transfer-pak", &junk_path],
            "cannot insert the Game Boy cartridge",
        ),
        (
            &[
                "--transfer-pak",
                &game_boy_path,
                "--game-boy-save",
                &short_path,
            ],
            "cannot insert the Game Boy cartridge",
        ),
        (
            &["--transfer-pak", &game_boy_path, "--pak-out", &pak_out],
            "requires a Controller Pak",
        ),
        (
            &[
                "--transfer-pak",
                &no_save_path,
                "--game-boy-save-out",
                &no_save_out,
            ],
            "--game-boy-save-out 1: the Game Boy cartridge keeps no save",
        ),
    ] {
        let output =
            pinch64(&[&["cartridge", "run", "--fields", "1"], extra, &[rom_path]].concat());
        assert!(!output.status.success(), "{extra:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(reason), "{extra:?}: {stderr}");
    }
    // A Transfer Pak stays in its slot: --pak-change is refused before boot.
    let output = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "2",
        "--transfer-pak",
        &game_boy_path,
        "--pak-change",
        "1:1=rumble",
        rom_path,
    ]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--pak-change cannot change port 1, which holds a Transfer Pak"),
        "{stderr}"
    );
    assert!(output.stdout.is_empty());
    // A start names each Game Boy ROM and save file by SHA-256, after
    // `port P` for ports 2–4. A movie with the same files replays.
    let clock_game_path = format!("3={}", clock_game.to_str().unwrap());
    let clock_save_path = format!("3={}", clock_in.to_str().unwrap());
    let paks = [
        "--transfer-pak",
        game_boy_path.as_str(),
        "--game-boy-save",
        save_path.as_str(),
        "--transfer-pak",
        clock_game_path.as_str(),
        "--game-boy-save",
        clock_save_path.as_str(),
    ];
    let movie = scratch.0.join("tpak.movie");
    let movie_path = movie.to_str().unwrap();
    let (output, recorded) = run_json(
        &rom,
        &[
            ["--fields", "2", "--replay-trace", "--movie-out", movie_path].as_slice(),
            &paks,
        ]
        .concat(),
    );
    assert!(output.status.success(), "{recorded}");
    let text = std::fs::read_to_string(&movie).unwrap();
    let start = format!(
        "start boot transfer {} gbsave {} port 3 transfer {} gbsave {}",
        sha256_hex(&game_boy_rom()),
        sha256_hex(&std::fs::read(&save).unwrap()),
        sha256_hex(&clock_rom),
        sha256_hex(&clock_save),
    );
    assert!(text.contains(&format!("{start}\n")), "{text}");
    let (output, replay) = run_json(&rom, &[["--movie", movie_path].as_slice(), &paks].concat());
    assert!(output.status.success(), "{replay}");
    assert_eq!(replay["movie"]["result"], "complete");
    assert_eq!(replay["movie"]["matched"], 2);
    assert_eq!(replay["paks"], recorded["paks"]);
    // Earlier v2 cold mounts use exactly this start. The CLI still
    // verifies across builds and reports the different core identity.
    assert!(text.starts_with("pinch64-movie 2\n"));
    let legacy = text.replacen(
        text.lines().nth(1).unwrap(),
        &format!("core {}", "ab".repeat(32)),
        1,
    );
    let legacy = scratch.file("legacy.movie", legacy.as_bytes());
    let (output, replay) = run_json(
        &rom,
        &[["--movie", legacy.to_str().unwrap()].as_slice(), &paks].concat(),
    );
    assert!(output.status.success(), "{replay}");
    assert_eq!(replay["movie"]["core"]["same"], false);
    assert_eq!(replay["movie"]["matched"], 2);
    // Without a Pak, or with another save file, the start differs and the
    // replay is refused before boot. The file's bytes are its identity, so
    // the same RAM and registers written at another time differ too.
    let blank = scratch.file("blank-in.sav", &[0; 0x2000]);
    let blank_path = format!("1={}", blank.to_str().unwrap());
    let mut later = clock_save.clone();
    let footer_time = later.len() - 8;
    later[footer_time..].copy_from_slice(&2_000_000_000_u64.to_le_bytes());
    let later = scratch.file("later.sav", &later);
    let later_path = format!("3={}", later.to_str().unwrap());
    let mut other_save = paks;
    assert_eq!(other_save[3], save_path);
    other_save[3] = &blank_path;
    let mut later_footer = paks;
    assert_eq!(later_footer[7], clock_save_path);
    later_footer[7] = &later_path;
    for extra in [&paks[..4], &other_save[..], &later_footer[..]] {
        let output = pinch64(
            &[
                &["cartridge", "run", "--movie", movie_path],
                extra,
                &[rom_path],
            ]
            .concat(),
        );
        assert!(!output.status.success(), "{extra:?}");
        assert!(output.stdout.is_empty(), "{extra:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(&format!("declares `{start}`")), "{stderr}");
    }
    // A declared start in an input script, as the desktop records one,
    // replays the same way.
    let script = format!(
        "program {}\n{start}\n0 0x0000 0 0\nend 2\n",
        sha256_hex(&transfer_pak_image())
    );
    let input = scratch.file("tpak.script", script.as_bytes());
    let input_path = input.to_str().unwrap();
    let (output, json) = run_json(
        &rom,
        &[["--fields", "2", "--input", input_path].as_slice(), &paks].concat(),
    );
    assert!(output.status.success(), "{json}");
    let output = pinch64(
        &[
            ["cartridge", "run", "--fields", "2", "--input", input_path].as_slice(),
            &other_save,
            &[rom_path],
        ]
        .concat(),
    );
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(&format!("declares `{start}`")), "{stderr}");
    // A trace checks the cartridges through the machine state: the same
    // files match every request, and another save diverges at once.
    let lines: Vec<&str> = recorded["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field["replay_trace"].as_str().unwrap())
        .collect();
    let trace = scratch.file("tpak.trace", (lines.join("\n") + "\n").as_bytes());
    let trace_path = trace.to_str().unwrap();
    let (output, json) = run_json(
        &rom,
        &[
            ["--fields", "2", "--verify-trace", trace_path].as_slice(),
            &paks,
        ]
        .concat(),
    );
    assert!(output.status.success(), "{json}");
    assert_eq!(
        json["verify_trace"],
        serde_json::json!({"result": "complete", "requests": 2, "matched": 2, "divergence": null})
    );
    let (output, json) = run_json(
        &rom,
        &[
            ["--fields", "2", "--verify-trace", trace_path].as_slice(),
            &other_save,
        ]
        .concat(),
    );
    assert_eq!(output.status.code(), Some(1), "{json}");
    assert_eq!(json["verify_trace"]["result"], "diverged");
    assert_eq!(json["verify_trace"]["divergence"]["request"], 0);
}

#[test]
fn an_empty_transfer_pak_reports_no_cartridge_and_replays() {
    let scratch = Scratch::new("empty-transfer-pak");
    let rom = scratch.file("tpak.z64", &transfer_pak_image());
    let rom_path = rom.to_str().unwrap();
    // Empty Paks in port 1 and in port 3, which uses the extra-port path,
    // report no cartridge and nothing to save.
    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "2",
            "--replay-trace",
            "--transfer-pak",
            "1=none",
            "--transfer-pak",
            "3=none",
        ],
    );
    assert!(output.status.success(), "{json}");
    let empty = serde_json::json!({"kind": "transfer_pak", "changed": false});
    assert_eq!(json["paks"], serde_json::json!([empty, null, empty, null]));
    let text = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "1",
        "--transfer-pak",
        "1=none",
        "--transfer-pak",
        "3=none",
        rom_path,
    ]);
    let stdout = String::from_utf8_lossy(&text.stdout);
    for port in [1, 3] {
        assert!(
            stdout.contains(&format!("Port {port} Transfer Pak with no cartridge")),
            "{text:?}"
        );
    }
    // A trace checks the empty Pak through the machine state: it matches
    // with the empty Pak and diverges at once with a cartridge in it.
    let lines: Vec<&str> = json["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field["replay_trace"].as_str().unwrap())
        .collect();
    let trace = scratch.file("empty.trace", (lines.join("\n") + "\n").as_bytes());
    let trace_path = trace.to_str().unwrap();
    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "2",
            "--verify-trace",
            trace_path,
            "--transfer-pak",
            "1=none",
            "--transfer-pak",
            "3=none",
        ],
    );
    assert!(output.status.success(), "{json}");
    assert_eq!(json["verify_trace"]["matched"], 2);
    let game_boy = scratch.file("game.gb", &game_boy_rom());
    let game_boy_path = format!("1={}", game_boy.to_str().unwrap());
    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "2",
            "--verify-trace",
            trace_path,
            "--transfer-pak",
            &game_boy_path,
            "--transfer-pak",
            "3=none",
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{json}");
    assert_eq!(json["verify_trace"]["divergence"]["request"], 0);
    // Empty is distinct from absent and takes no save.
    let movie = scratch.0.join("plain.movie");
    let (output, json) = run_json(
        &rom,
        &["--fields", "2", "--movie-out", movie.to_str().unwrap()],
    );
    assert!(output.status.success(), "{json}");
    let plain = scratch.file(
        "plain.script",
        format!(
            "program {}\nstart boot\n0 0x0000 0 0\nend 2\n",
            sha256_hex(&transfer_pak_image())
        )
        .as_bytes(),
    );
    let save = scratch.file("save.sav", &[0; 0x2000]);
    let save_path = format!("1={}", save.to_str().unwrap());
    let empty_movie = scratch.0.join("empty.movie");
    for option in ["--movie-out", "--movie"] {
        let (output, json) = run_json(
            &rom,
            &[
                "--fields",
                "2",
                "--transfer-pak",
                "1=none",
                option,
                empty_movie.to_str().unwrap(),
            ],
        );
        assert!(output.status.success(), "{json}");
    }
    assert!(
        std::fs::read_to_string(&empty_movie)
            .unwrap()
            .contains("transfer none")
    );
    for (extra, reason) in [
        (
            ["--movie", movie.to_str().unwrap()].as_slice(),
            "transfer none",
        ),
        (&["--input", plain.to_str().unwrap()], "transfer none"),
        (
            &["--game-boy-save", &save_path],
            "--game-boy-save 1 needs a Game Boy cartridge",
        ),
        (
            &["--game-boy-save-out", &save_path],
            "--game-boy-save-out 1 needs a Game Boy cartridge",
        ),
        (
            &["--transfer-pak", "1=none"],
            "more than one Pak for port 1",
        ),
        (&["--rumble-pak"], "more than one Pak for port 1"),
        (
            &["--pak-change", "1:1=rumble"],
            "--pak-change cannot change port 1, which holds a Transfer Pak",
        ),
    ] {
        let output = pinch64(
            &[
                &[
                    "cartridge",
                    "run",
                    "--fields",
                    "2",
                    "--transfer-pak",
                    "1=none",
                ],
                extra,
                &[rom_path],
            ]
            .concat(),
        );
        assert!(!output.status.success(), "{extra:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(reason), "{extra:?}: {stderr}");
    }
}

/// Port 4 frames for the Snap Station guests, at `RDP_LIST`: the status
/// query, a read of block 0xc000 (address CRC 0x1b) and a write of 32
/// bytes of `step` there.
fn snap_station_frames(step: u8) -> Vec<u32> {
    let mut write = vec![0x03, 0xc0, 0x1b];
    write.extend([step; 32]);
    let frames = [
        pak_frame(4, &[0x00], 3),
        pak_frame(4, &[0x02, 0xc0, 0x1b], 33),
        pak_frame(4, &write, 1),
    ];
    frames
        .as_flattened()
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(u32::from_be_bytes)
        .collect()
}

/// The last data byte of the 0xc000 read: port 4's packet follows three
/// skipped channels, then TX, RX, command and two address bytes.
const SNAP_STEP_REPLY: u32 = PAK_REPLIES + 3 + 5 + 31;

/// Report the station, read its step, and write `step` unless the step
/// read is already `step`; then show green.
fn snap_station_image(step: u8) -> Vec<u8> {
    let mut code = joybus_exchange(RDP_LIST, PAK_REPLIES);
    code.extend(joybus_exchange(RDP_LIST + 64, PAK_REPLIES));
    let write = joybus_exchange(RDP_LIST + 128, PAK_STATUS_FRAME);
    code.extend([
        0x3c0c_a000,                      // t4 = uncached RDRAM
        0x918b_0000 | SNAP_STEP_REPLY,    // t3 = the step read
        0x340d_0000 | u32::from(step),    // t5 = step
        0x116d_0000 | write.len() as u32, // beq t3, t5, past the write
        0,
    ]);
    code.extend(write);
    code.extend(cpu_fill_green());
    code.extend(video());
    code.extend(IDLE);
    image(&code, &snap_station_frames(step))
}

#[test]
fn the_snap_station_resets_the_console_when_the_game_asks() {
    let scratch = Scratch::new("snap-station-reset");
    let rom = scratch.file("reset.z64", &snap_station_image(0x5a));
    let step = format!("{SNAP_STEP_REPLY:#x}:1");
    // The first boot reads step 0 and writes 0x5a, so the run resets the
    // console before request 1. The station keeps its step, so the second
    // boot reads 0x5a and writes nothing.
    let (output, report) = run_json(
        &rom,
        &["--fields", "3", "--snap-station", "--memory", &step],
    );
    assert!(output.status.success(), "{report}");
    assert_eq!(
        report["snap_station"],
        serde_json::json!({
            "port": 4,
            "step": 0x5a,
            "photos_shown": 0,
            "photos_captured": null,
            "photos_missed": null,
            "resets_before": [1],
            "reset_due": false,
            "out": null,
        })
    );
    assert_eq!(report["memory"][0]["sha256"], sha256_hex(&[0x5a]).as_str());
    let mut timing = exact_timing();
    timing["effective"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "event": "reset", "request": 1, "ticks": 0, "profile": exact_timing()["requested"]
        }));
    assert_eq!(report["timing"], timing);
    // The reset waits for the next request, so a run that ends with the
    // request that asked for it reports that request's console: the first
    // boot read step 0.
    let (output, report) = run_json(
        &rom,
        &["--fields", "1", "--snap-station", "--memory", &step],
    );
    assert!(output.status.success(), "{report}");
    assert_eq!(
        report["snap_station"]["resets_before"],
        serde_json::json!([])
    );
    assert_eq!(report["snap_station"]["reset_due"], true);
    assert_eq!(report["memory"][0]["sha256"], sha256_hex(&[0x00]).as_str());
    assert_eq!(
        report["paks"],
        serde_json::json!([null, null, null, {"kind": "snap_station", "step": 0x5a, "photos_shown": 0}])
    );
    // Port 4 is the station's, a station takes no Pak beside it, and
    // movies do not record it.
    let script = scratch.file("port4.txt", b"0 port 4 0x0000 0 0\n");
    // The conflicting input stops this run before its first field.
    // A request for fast timing does not mean it ran.
    let (failed, report) = run_json(
        &rom,
        &[
            "--fields",
            "2",
            "--fast",
            "--snap-station",
            "--input",
            script.to_str().unwrap(),
        ],
    );
    assert_eq!(failed.status.code(), Some(1));
    assert_eq!(report["fields"], serde_json::json!([]));
    assert_eq!(report["timing"]["requested"], fast_profile());
    assert_eq!(report["timing"]["effective"], serde_json::json!([]));
    // A conflict one request later cannot undo the reset that already
    // happened before the runner checked the input.
    let late = scratch.file("later.txt", b"1 port 4 0x0000 0 0\n");
    let (failed, report) = run_json(
        &rom,
        &[
            "--fields",
            "2",
            "--snap-station",
            "--input",
            late.to_str().unwrap(),
        ],
    );
    assert_eq!(failed.status.code(), Some(1));
    assert_eq!(report["fields"].as_array().unwrap().len(), 1);
    assert_eq!(
        report["snap_station"]["resets_before"],
        serde_json::json!([1])
    );
    assert_eq!(report["timing"], timing);
    let rom_path = rom.to_str().unwrap();
    let movie = scratch.0.join("snap.movie");
    let record = scratch.0.join("snap.code");
    for (extra, reason) in [
        (
            ["--input", script.to_str().unwrap()].as_slice(),
            "port 4, which holds the Snap Station",
        ),
        (&["--port-rumble-pak", "4"], "more than one Pak for port 4"),
        (&["--movie-out", movie.to_str().unwrap()], "--movie-out"),
        // Diagnostics that live in the machine do not survive its reset.
        (&["--ai-activity"], "--ai-activity does not survive"),
        (
            &["--code-record", record.to_str().unwrap()],
            "--code-record does not survive",
        ),
    ] {
        let mut args = vec!["cartridge", "run", "--fields", "2", "--snap-station"];
        args.extend_from_slice(extra);
        args.push(rom_path);
        let output = pinch64(&args);
        assert_eq!(
            output.status.code(),
            if reason == "--movie-out" {
                Some(2)
            } else {
                Some(1)
            },
            "{reason}"
        );
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(text.contains(reason), "{reason}: {text}");
    }
}

#[cfg(feature = "rdp")]
#[test]
fn the_snap_station_keeps_each_photo_the_game_shows() {
    let scratch = Scratch::new("snap-station-photo");
    let rom = scratch.file("photo.z64", &snap_station_image(0x02));
    let out = scratch.0.join("photos");
    std::fs::create_dir(&out).unwrap();
    // The game shows one photo at boot; a field a quarter second later,
    // about 15 fields, is kept.
    let (output, report) = run_json(
        &rom,
        &[
            "--fields",
            "30",
            "--render",
            "--snap-station",
            "--snap-station-out",
            out.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{report}");
    assert_eq!(report["snap_station"]["photos_shown"], 1);
    assert_eq!(
        report["snap_station"]["photos_captured"],
        serde_json::json!([1])
    );
    let photo = std::fs::read(out.join("photo-01.ppm")).unwrap();
    let header = b"P6\n640 240\n255\n";
    assert_eq!(&photo[..header.len()], header);
    // The kept field is one the run scanned out, a quarter second (15 or
    // 16 fields) after the guest showed the photo during request 0, and it
    // shows the guest's green screen.
    let pixels = &photo[header.len()..];
    let digest = sha256_hex(pixels);
    let kept: Vec<usize> = report["fields"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .filter(|(_, field)| field["scanout"]["rgb_sha256"] == digest.as_str())
        .map(|(index, _)| index)
        .collect();
    assert!(
        kept.iter().any(|index| (14..=16).contains(index)),
        "{kept:?}"
    );
    // Sample away from the VI window's blanked edges; only the upper five
    // bits of each channel are specified (see `rendered`).
    for (x, y) in [(16, 1), (320, 120), (624, 237)] {
        let at = 3 * (y * WIDTH + x) as usize;
        let pixel = [pixels[at] >> 3, pixels[at + 1] >> 3, pixels[at + 2] >> 3];
        assert_eq!(pixel, [0, 31, 0], "green at ({x}, {y})");
    }
    // A second run would replace it, which is refused.
    let (output, report) = run_json(
        &rom,
        &[
            "--fields",
            "30",
            "--render",
            "--snap-station",
            "--snap-station-out",
            out.to_str().unwrap(),
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{report}");
    // A directory that does not exist fails before the run.
    let (output, report) = run_json(
        &rom,
        &[
            "--fields",
            "30",
            "--render",
            "--snap-station",
            "--snap-station-out",
            scratch.0.join("missing").to_str().unwrap(),
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{report}");
    assert!(report.get("snap_station").is_none(), "{report}");
    // Ending within the hold misses the photo.
    let (output, report) = run_json(&rom, &["--fields", "5", "--render", "--snap-station"]);
    assert!(output.status.success(), "{report}");
    assert_eq!(
        report["snap_station"]["photos_missed"],
        serde_json::json!([1])
    );
}

#[cfg(feature = "rdp")]
#[test]
fn flat_shape_follows_the_camera_to_only_one_triangle() {
    // Two 128-pixel spans, each a left-major triangle with parallel edges.
    // The RSP computes the first left edge from the widened projection.
    let mut data = vec![0; 16];
    data[0] = 0x10000;
    data[2] = 2;
    data[5] = 0xffffffff;
    data[7] = 0xffec0000;
    data[8] = 0x80000000;
    data.extend([
        0x8c010000, // lw at,0(zero) = 1.0 (integer column)
        0x000109c0, // sll at,at,7
        0xac010138, // sw at, first XH
        0, 0, 0, 0, 0, 0, 0, 0, 0x0000000d,
    ]);
    let list = RDP_LIST + data.len() as u32 * 4;
    data.extend([
        0x3f10027f,
        FB,
        0x2d000000,
        0xa00380,
        0x2f000000,
        0x0200,
        0x3a000000,
        0xff0000ff,
        0x3cffffff,
        0xfffdf6fb,
        0x08800200,
        0x02000100,
        256 << 16,
        0,
        0,
        0,
        256 << 16,
        0,
        0x08800200,
        0x02000100,
        512 << 16,
        0,
        384 << 16,
        0,
        512 << 16,
        0,
        0x29000000,
        0,
    ]);
    let mut code = video();
    // Wait long enough for VI scanout before using the color image.
    code.extend([0x3c0a000c, 0x254affff, 0x1540fffe, 0]);
    code.extend(cpu_fill_green());
    code.push(0x3c08a404);
    let dma = |code: &mut Vec<u32>, sp, ram, len: u32, to_ram| {
        code.extend(store(0, sp));
        code.extend(store(4, ram));
        code.extend(store(if to_ram { 12 } else { 8 }, len - 1));
        code.extend([0x8d090018, 0x1520fffe, 0]);
    };
    dma(&mut code, 0x1000, RDP_LIST + 64, 48, false);
    dma(&mut code, 0x100, list, 112, false);
    dma(&mut code, 0, RDP_LIST, 64, false);
    code.extend(store(16, 1)); // clear halt
    code.extend([0x8d090010, 0x31290001, 0x1120fffd, 0]);
    dma(&mut code, 0x100, list, 112, true);
    code.push(0x3c08a410);
    code.extend(store(0, list));
    code.extend(store(4, list + 112));
    code.extend(IDLE);
    let scratch = Scratch::new("flat-shape");
    let rom = scratch.file("art.z64", &image(&code, &data));
    for native in [false, true] {
        if native && !cfg!(feature = "native-rsp") {
            continue;
        }
        for enabled in [false, true] {
            let mut args = vec![
                "--fields",
                "8",
                "--render",
                "--wider-view",
                "--memory",
                "0x100000:307200",
            ];
            if enabled {
                args.push("--flat-shape");
            }
            if native {
                args.push("--require-rsp-segment");
            }
            let (status, json) = run_json_with(
                Command::new(env!("CARGO_BIN_EXE_pinch64"))
                    .env("PINCH64_NATIVE_RSP", if native { "1" } else { "0" }),
                &rom,
                &args,
            );
            assert!(status.status.success(), "{json}");
            // A 4:3 score at x=384..512 appears at x=368..464 on 16:9.
            let flat = if enabled { 368..464 } else { 384..512 };
            let expected: Vec<_> = (0..HEIGHT)
                .flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
                .flat_map(|(x, y)| {
                    if (64..128).contains(&y) && ((128..256).contains(&x) || flat.contains(&x)) {
                        RED
                    } else {
                        GREEN
                    }
                    .to_be_bytes()
                })
                .collect();
            assert_eq!(
                json["memory"][0]["sha256"],
                sha256_hex(&expected),
                "native {native}, enabled {enabled}"
            );
        }
    }
}

/// A byte restore has no marks, so flat artwork may stay wide at first. The
/// game draws the same score again and again, and it returns to its shape.
#[cfg(feature = "rdp")]
#[test]
fn flat_shape_returns_after_a_restored_state() {
    let list = [
        0x3f10027f,
        FB,
        0x2d000000,
        0xa00380,
        0x2f300000,
        0,
        0x37000000,
        0x07c107c1,
        0x369fc37c,
        0,
        0x27000000,
        0,
        0x2f000000,
        0x0200,
        0x3a000000,
        0xff0000ff,
        0x3cffffff,
        0xfffdf6fb,
        0x08800200,
        0x02000100,
        512 << 16,
        0,
        384 << 16,
        0,
        512 << 16,
        0,
        0x29000000,
        0,
    ];
    let mut code = video();
    let again = code.len();
    code.extend([0x3c0a0004, 0x254affff, 0x1540fffe, 0]);
    code.extend(submit(list.len() as u32));
    let back = (again as i32 - code.len() as i32 - 1) as u16;
    code.extend([0x1000_0000 | u32::from(back), 0]);
    let scratch = Scratch::new("flat-restore");
    let rom = scratch.file("score.z64", &image(&code, &list));
    let picture = |extra: &[&str]| {
        let mut args = vec!["--render", "--wider-view", "--memory", "0x100000:307200"];
        args.extend(extra);
        let (status, mut json) = run_json(&rom, &args);
        assert!(status.status.success(), "{json}");
        if extra.contains(&"--roundtrip-after") {
            assert_restored_roundtrip(&mut json, 20);
        }
        json["memory"][0]["sha256"].clone()
    };
    let restored = ["--flat-shape", "--roundtrip-after", "20", "--fields"];
    let wide = picture(&["--fields", "60"]);
    let flat = picture(&["--fields", "60", "--flat-shape"]);
    assert_ne!(wide, flat);
    assert_eq!(picture(&[&restored[..], &["60"]].concat()), flat);
    assert_eq!(picture(&[&restored[..], &["22"]].concat()), wide);
}

/// A texture copy large enough to request bars, then fill and flipped
/// rectangles and a triangle. Only the VI origin changes. A same-sized
/// scratch image must keep every byte and the original draw count.
#[cfg(feature = "rdp")]
#[test]
fn flat_shape_never_draws_into_an_unseen_image() {
    let list = [
        0x3f10027f,
        FB,
        0x2d000000,
        0xa00380,
        0x37000000,
        0xf801f801,
        0x2f200000,
        0,
        0x249fc37c,
        0,
        0,
        0x10000400,
        0x27000000,
        0,
        0x29000000,
        0,
        0x2f300000,
        0,
        0x363fc1fc,
        0x00100080,
        0x27000000,
        0,
        0x2f000000,
        0x200,
        0x3a000000,
        0xff0000ff,
        0x3cffffff,
        0xfffdf6fb,
        0x25300180,
        0x00100080,
        0,
        0x04000400,
        // A menu triangle reaching both edges, only on rows 64..128.
        0x08800200,
        0x02000100,
        640 << 16,
        0,
        0,
        0,
        640 << 16,
        0,
        // A one-to-one point-sampled texture becomes minified. The
        // temporary sample mode must also leave an unseen target alone.
        0x2f000c00,
        0x200,
        0x24300180,
        0x00100080,
        0,
        0x04000400,
        // An opaque alpha-tested cutout. Both samples must stay within
        // the same scanned image, even when the stride is one pixel longer.
        0xef008cff,
        0x0f0a4201,
        0x24300180,
        0x00100080,
        0,
        0x04000400,
        0x29000000,
        0,
    ];
    let scratch = Scratch::new("flat-destination");
    for (shown, short, tiled, fields) in [
        (false, false, false, 0),
        (true, false, false, 0),
        (true, true, false, 0),
        (false, false, true, 0),
        (true, true, true, 0),
        (false, false, true, 1),
        (true, false, true, 2),
    ] {
        let mut list = list.to_vec();
        if tiled {
            // No prior fill color. Replace its command with a pipe sync
            // so the submission still splits at the same word.
            list[4..6].copy_from_slice(&[0x27000000, 0]);
            // Two 320-pixel tiles and a blended overlay in the same submission.
            list.splice(
                8..12,
                [
                    0x244fc37c, 0, 0, 0x10000400, 0x249fc37c, 0x500000, 0, 0x10000400, 0x27000000,
                    0, 0x2f000000, 0x4000, 0x36a00380, 0,
                ],
            );
        }
        let mut code = video();
        if short {
            // A 640-pixel stride with just 639 columns sampled.
            code.extend(store(0x24, 0x006c_02eb));
        }
        if fields != 0 {
            code.extend(store(0, 0x3342));
            code.extend(store(0x34, 0x02000800));
            if fields == 2 {
                code.extend([0x3c0a000c, 0x254affff, 0x1540fffe, 0]);
                code.extend(store(4, FB + 1280));
            }
        }
        if !shown && fields == 0 {
            code.extend(store(4, FB + 0x80000));
        }
        code.extend([0x3c0a000c, 0x254affff, 0x1540fffe, 0]);
        code.extend(cpu_fill_green());
        if tiled {
            // End the first submission between tiles. Leave the DPC
            // current address there, then extend the list through sync.
            code.extend(submit(12));
            code.extend(store(4, RDP_LIST + 4 * list.len() as u32));
        } else {
            code.extend(submit(list.len() as u32));
        }
        code.extend(IDLE);
        let rom = scratch.file(
            if short {
                "short.z64"
            } else if shown {
                "shown.z64"
            } else {
                "scratch.z64"
            },
            &image(&code, &list),
        );
        let args = [
            "--fields",
            "8",
            "--wider-view",
            "--render",
            "--rdp-draws",
            "--memory",
            "0x100000:307200",
        ];
        let (status, base) = run_json(&rom, &args);
        assert!(status.status.success(), "{base}");
        let mut options = args.to_vec();
        options.push("--flat-shape");
        let out = scratch
            .0
            .join(if tiled { "tiles.bin" } else { "short.bin" });
        if short {
            options.extend(["--memory-out", out.to_str().unwrap()]);
        }
        let run = |defer: &str, args: &[&str]| {
            let (status, report) = run_json_with(
                Command::new(env!("CARGO_BIN_EXE_pinch64")).env("PINCH64_RDP_DEFER", defer),
                &rom,
                args,
            );
            assert!(status.status.success(), "{report}");
            report
        };
        let changed = run("1", &options);
        if tiled {
            let mut immediate = args.to_vec();
            immediate.push("--flat-shape");
            let separate = run("0", &immediate);
            assert_eq!(changed["memory"], separate["memory"]);
        }
        if short {
            let bytes = std::fs::read(out).unwrap();
            assert_eq!(bytes.len(), 307_200);
            for line in bytes.as_chunks::<1280>().0 {
                assert_eq!(&line[1278..], &GREEN.to_be_bytes());
            }
        }
        let draws = |report: &Value, key: &str| {
            report["fields"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|f| f["rdp_draws"]["targets"].as_array().unwrap())
                .map(|t| t[key].as_u64().unwrap())
                .sum::<u64>()
        };
        let original = 1 + u64::from(tiled);
        assert_eq!(draws(&base, "fill_rectangles"), original);
        assert_eq!(
            draws(&changed, "texture_rectangles"),
            draws(&base, "texture_rectangles") + 2 * u64::from(shown)
        );
        assert_eq!(
            draws(&changed, "fill_rectangles"),
            original + if shown { 4 } else { 0 },
            "tiled={tiled}, fields={fields}"
        );
        assert_eq!(base["memory"] != changed["memory"], shown);
    }
}

/// A red diagonal, one visible texel per row. Two middle texels must
/// share a column when four source columns shrink to three.
#[cfg(feature = "rdp")]
#[test]
fn flat_shape_preserves_one_texel_strokes() {
    let mut list = vec![
        0x3f10027f,
        FB,
        0x2d000000,
        0xa003c0,
        0x3d100003,
        RDP_LIST + 128,
        0x35100200,
        0,
        0x34000000,
        0xc010,
        0x27000000,
        0,
        0x32000000,
        0xc010,
        0x2f000cff,
        0x0f0a4201,
        0x3cffffff,
        0xfffcf279, // TEXEL0
        0x39000000,
        128,
        0x24110094,
        0x100080,
        0,
        0x04000400,
        0x29000000,
        0,
    ];
    let mut code = video();
    code.extend([0x3c0a000c, 0x254affff, 0x1540fffe, 0]);
    code.extend(cpu_fill_green());
    code.extend(submit(list.len() as u32));
    code.extend(IDLE);
    list.resize(32, 0);
    list.extend([0xf8010000, 0, 0xf801, 0, 0, 0xf8010000, 0, 0xf801]);
    // The last row puts blue immediately after red, both opaque.
    list.extend([0xf801, 0x003f0000]);
    let scratch = Scratch::new("flat-strokes");
    let rom = scratch.file("diagonal.z64", &image(&code, &list));
    for enabled in [false, true] {
        let out = scratch.0.join(if enabled { "on.bin" } else { "off.bin" });
        let mut args = vec![
            "--fields",
            "8",
            "--wider-view",
            "--render",
            "--memory",
            "0x100000:307200",
            "--memory-out",
            out.to_str().unwrap(),
        ];
        if enabled {
            args.push("--flat-shape");
        }
        let (status, json) = run_json(&rom, &args);
        assert!(status.status.success(), "{json}");
        let bytes = std::fs::read(out).unwrap();
        let outline = &bytes.as_chunks::<1280>().0[36].as_chunks::<2>().0;
        if enabled {
            let mixed = u16::from_be_bytes(outline[129]);
            assert!((14..=17).contains(&(mixed >> 11)), "red in {mixed:04x}");
            assert!(
                (14..=17).contains(&((mixed >> 1) & 31)),
                "blue in {mixed:04x}"
            );
            assert_eq!(mixed & 0x7c0, 0);
        } else {
            assert_eq!(u16::from_be_bytes(outline[65]), RED);
            assert_eq!(u16::from_be_bytes(outline[66]), 0x003f);
        }
        for (row, line) in bytes.as_chunks::<1280>().0[32..36].iter().enumerate() {
            let strokes: Vec<_> = line
                .as_chunks::<2>()
                .0
                .iter()
                .enumerate()
                .filter_map(|(x, pixel)| (u16::from_be_bytes(*pixel) != GREEN).then_some(x))
                .collect();
            assert_eq!(
                strokes,
                [if enabled {
                    [128, 129, 129, 130][row]
                } else {
                    64 + row
                }],
                "row {row}, enabled {enabled}"
            );
        }
    }
}
