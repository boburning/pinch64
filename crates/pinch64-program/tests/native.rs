// SPDX-License-Identifier: GPL-3.0-or-later

//! Independent public controls for the Linux research binaries. Build
//! pinch64 and pinch64-hybrid in the same target directory and profile.
//! Run with cargo test -p pinch64-program --test native -- --ignored.

#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

#[path = "native/build.rs"]
mod build;
#[path = "native/cartridge.rs"]
mod cartridge;
#[path = "native/fallback.rs"]
mod fallback;
#[path = "native/learn.rs"]
mod learn;
#[path = "native/live.rs"]
mod live;
#[path = "support/plan.rs"]
mod plan;
#[path = "native/rebuild.rs"]
mod rebuild;
#[path = "../../pinch64-artifacts/tests/support/mod.rs"]
mod support;
#[path = "native/trial.rs"]
mod trial;

use pinch64_fixtures::{compute, image, production, rsp_compute, store};
use pinch64_program::{digest, process};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const PROGRAM: &str = env!("CARGO_BIN_EXE_pinch64-program");
const ENTRY: u32 = 0x8001_0000;
const CART: &str = "guest.z64";
const PLAN: &str = "cpu plan";
const MAP: &str = "public.toml";
const RECORD: &str = "first run";
const BUS: &str = "first run/bus.log";
const IDENTITY: &str = "first run/identity.json";
const REPLAY: [&str; 4] = ["bus-replay", "--identity", IDENTITY, BUS];

fn sibling(name: &str) -> PathBuf {
    Path::new(PROGRAM).with_file_name(name)
}

fn n(value: &Value) -> u64 {
    value.as_u64().unwrap()
}

fn array(value: &Value) -> &[Value] {
    value.as_array().unwrap()
}

fn hash(path: &Path) -> String {
    digest(&fs::read(path).unwrap())
}

fn private(path: &Path) {
    assert_eq!(fs::metadata(path).unwrap().permissions().mode() & 0o077, 0);
}

fn hex(value: &Value) {
    let s = value.as_str().unwrap();
    assert!(s.len() == 64 && s.bytes().all(|c| matches!(c,b'0'..=b'9'|b'a'..=b'f')));
}

fn words(code: &[u32]) -> String {
    code.iter()
        .map(|w| format!("{w:08x}"))
        .collect::<Vec<_>>()
        .join(",")
}

// Install a kernel that counts four syscalls in s5 and resumes after each
// one. Keep the vector outside the native plan. Run arithmetic alongside
// the scalar/vector RSP guest.
fn guest() -> Vec<u32> {
    let mut code = vec![0x4080_6000, 0x3c08_a000];
    let handler = [
        0x401a_7000,
        0x275a_0004,
        0x409a_7000,
        0x26b5_0001,
        0x4200_0018,
    ];
    for (i, word) in handler.into_iter().enumerate() {
        code.extend(store(8, 0x180 + 4 * i as i32, word));
    }
    code.push(0x2415_0000);
    code.extend([0x0000_000c; 4]);
    code.extend(rsp_compute());
    code
}

struct Work(tempfile::TempDir);

impl Work {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }
    fn root(&self) -> &Path {
        self.0.path()
    }
    fn path(&self, name: &str) -> PathBuf {
        self.root().join(name)
    }
    fn text(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).unwrap()
    }
    fn bytes(&self, name: &str) -> Vec<u8> {
        fs::read(self.path(name)).unwrap()
    }
    fn read(&self, name: &str) -> Value {
        serde_json::from_slice(&self.bytes(name)).unwrap()
    }
    fn put(&self, name: &str, data: impl AsRef<[u8]>) {
        fs::write(self.path(name), data).unwrap();
    }

    fn compatibility(code: &[u32]) -> Self {
        let work = Self::new();
        work.put(CART, image(code));
        work.put(PLAN, format!("80000400 {}\n", words(code)));
        work
    }

    fn production(full: bool) -> Self {
        let work = Self::new();
        let code = guest();
        let (rom, offset) = production(&code, ENTRY);
        work.put(CART, rom);
        // Map the authored runs of CPU instructions, leaving the exception
        // vector to the interpreter in both trials.
        let size = 4 * code.len() as u32;
        let end = ENTRY + size;
        let launch = end - 4 * rsp_compute().len() as u32;
        let compute = end - 4 * compute().len() as u32;
        let mut functions = vec![("install", ENTRY, launch), ("start", launch, compute)];
        if full {
            functions.push(("compute", compute, end));
        }
        let entries = functions
            .into_iter()
            .map(|(name, pc, end)| {
                format!(
                    "{{ name = \"{name}\", vram = {pc:#x}, size = {} }}",
                    end - pc
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        work.put(MAP,format!("[[section]]\nname = \".text\"\nrom = {offset}\nvram = {ENTRY:#x}\nsize = {size}\nfunctions = [{entries}]\n"));
        work
    }

    fn cmd(&self, binary: &Path, args: &[&str]) -> Command {
        let mut command = process::command(binary).unwrap();
        command.current_dir(self.root()).args(args);
        command
    }

    fn hybrid(&self, args: &[&str]) -> Command {
        let mut cmd = self.cmd(&sibling("pinch64-hybrid"), &["cartridge"]);
        cmd.args(args);
        cmd
    }

    /// Keep diagnostics separate from evidence. Use files instead of pipes
    /// so a lengthy log cannot block a bounded child.
    fn output(&self, cmd: &mut Command, status: i32, timeout: u64) -> (Vec<u8>, String) {
        cmd.stdout(fs::File::create(self.path("stdout")).unwrap())
            .stderr(fs::File::create(self.path("stderr")).unwrap());
        let actual = process::bounded(cmd, Duration::from_secs(timeout)).unwrap();
        let errors = self.text("stderr");
        assert_eq!(actual.code(), Some(status), "{cmd:?}\n{errors}");
        (self.bytes("stdout"), errors)
    }

    fn check(&self, cmd: &mut Command, status: i32) -> Value {
        let (out, err) = self.output(cmd, status, 60);
        if status != 0 {
            assert!(out.is_empty());
            return Value::String(err);
        }
        serde_json::from_slice(&out).unwrap()
    }

    fn invoke(&self, args: &[&str]) -> Value {
        self.check(&mut self.hybrid(args), 0)
    }

    fn refused(&self, args: &[&str], status: i32) -> String {
        self.check(&mut self.hybrid(args), status)
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn tool(&self, args: &[&str]) -> Value {
        self.check(&mut self.cmd(Path::new(PROGRAM), args), 0)
    }

    fn mock_compiler(&self) -> PathBuf {
        support::binary(self.root(), "compiler.rs", "clang")
    }
}

fn contract() -> Value {
    json!({"drawing_percent":100,"timing":{"name":"fast","version":8,"costs":{
        "slice_ticks":3072,"idle_slice_ticks":24576,"burst_instruction_ticks":1,"line_fill_ticks":44,"rsp_half_ticks":3}}})
}

fn total(value: &Value, keys: &[&str]) -> u64 {
    keys.iter().map(|k| n(&value[k])).sum()
}

fn check_guest(report: &Value, rom: &Path) -> u64 {
    assert_eq!(report["rom_sha256"], hash(rom));
    hex(&report["state_digest"]);
    assert_eq!(report["timing"], contract()["timing"]);
    assert_eq!(report["drawing_percent"], 100);
    assert!(n(&report["rsp"]["compiled"]) > 0);
    assert_eq!(report["cpu"]["gpr"][21], 4);
    let laps = n(&report["cpu"]["gpr"][11]);
    assert!(laps > 0);
    let [first, last] = array(&report["fields"]) else {
        panic!()
    };
    assert!(n(&report["takeover_ticks"]) < n(&first["event_tick"]));
    assert!(n(&first["event_tick"]) < n(&last["event_tick"]));
    let retired = n(&last["at"]["retired"]);
    assert!(n(&first["at"]["retired"]) < retired);
    assert_eq!(last["ticks"], report["cpu"]["time"]);
    assert_eq!(last["at"]["faults"], 4);
    assert!(retired >= 11 * laps - 2);
    retired
}

fn check_share(run: &Value, retired: u64) {
    let share = &run["share"];
    assert_eq!(
        total(
            share,
            &[
                "compiled",
                "interpreted",
                "stepped_inside",
                "stepped_outside"
            ]
        ),
        retired
    );
    assert!(n(&share["by_word"]) <= n(&share["compiled"]));
}

fn check_requests(w: &Work, run: &Value) {
    let [first, second] = array(&run["share_by_request"]) else {
        panic!()
    };
    let [a, b] = array(&run["report"]["fields"]) else {
        panic!()
    };
    assert_eq!(first["request"], 0);
    assert_eq!(second["request"], 1);
    let prefix = w.invoke(&["run", "--fields", "1", CART, "--plan", PLAN]);
    assert_eq!(prefix["report"]["fields"][0], *a);
    assert_eq!(first["share"], prefix["share"]);
    let cut = n(&a["at"]["retired"]);
    check_share(first, cut);
    check_share(second, n(&b["at"]["retired"]) - cut);
    for path in [
        "compiled",
        "interpreted",
        "stepped_inside",
        "stepped_outside",
        "by_word",
    ] {
        assert_eq!(
            n(&first["share"][path]) + n(&second["share"][path]),
            n(&run["share"][path]),
            "{path}"
        );
    }
}

fn check_receipt(receipt: &Value, report: &Value) {
    assert_eq!(receipt["at"], report["fields"][1]["at"]);
    assert_eq!(receipt["contract"], contract());
    assert_eq!(receipt["starts"], 1);
    assert_eq!(receipt["checkpoints"], 2);
}

fn check_replay(replay: &Value, receipt: &Value, retired: u64) {
    assert_eq!(replay["execution"], "untimed");
    assert_eq!(replay["recording"], *receipt);
    assert_eq!(replay["faults"], 4);
    assert_eq!(replay["checkpoints"], 2);
    assert_eq!(
        total(replay, &["compiled", "interpreted", "stepped"]),
        retired
    );
}
