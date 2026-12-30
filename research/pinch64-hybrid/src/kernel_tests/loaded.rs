// SPDX-License-Identifier: GPL-3.0-or-later

//! Compare each word before any fallback. The live kernel tests also
//! check what the reference does with a refused word after this point.

use super::Exit;
use super::words::{Sample, State, samples};
use pinch64_host::sha256_hex;
use pinch64_hybrid::{Access, Burst, Interpreter, Page, compile::Prepared};
use std::fmt::Write;
use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::process::Command;
use std::sync::Arc;

impl Sample {
    fn run(&self, single: bool, functions: Option<&Arc<Prepared>>) -> (bool, State) {
        let mut actual = self.before;
        let mut ram = self.ram();
        let initial = ram;
        let mut cpu = match functions {
            Some(code) => Interpreter::with_functions(ram.len(), Arc::clone(code)),
            None => Interpreter::new(ram.len()),
        };
        // Exercise the base runtime's tail-call chain as well as its
        // single-word diagnostic entry. The cold fetch ends the burst.
        let budget = if single { 512 } else { 1 };
        let mut b = Burst {
            gpr: &mut actual.r,
            fpr: &mut actual.f,
            hi: &mut actual.hi,
            lo: &mut actual.lo,
            fcsr: &mut actual.fcsr,
            interrupts: None,
            cop1: self.cop1,
            full_fpr: self.cop1,
            inexact_missing: false,
            pc: actual.pc,
            slot: None,
            ram: &mut ram,
            hidden: &mut [0; 8192],
            written: &mut [0],
            fill: &mut |va| {
                (va >> 30 == 2).then_some(Page {
                    physical: va & 0x1fff_f000,
                    read: Access::Ready,
                    write: Access::Ready,
                })
            },
            clear: &|_, _| true,
            fetched: &mut [0; 512],
            data: &mut self.data(),
            unwritten: &mut [[0; 16]; 512],
            cached_segment: 4,
            posted: &mut [0; 128],
            posted_old: &mut [[0; 16]; 128],
            posts: &mut 0,
            rsp_runs: false,
            fill_cost: 44,
            data_fill_cost: 44,
            budget,
            single,
        };
        let report = cpu.run(&mut b);
        assert_eq!(b.slot, None, "{}", self.name);
        assert_eq!((report.data_fills, report.inexact_reads), (0, 0));
        assert!(b.ram == initial && b.hidden.iter().all(|&x| x == 0) && b.written == [0]);
        let retired = match (report.exit, report.retired) {
            (Exit::Quantum, 1) => {
                assert_eq!(report.fills, 1);
                assert_eq!(report.left, i64::from(budget) - 45 - report.stalls as i64);
                true
            }
            (Exit::Step, 0) => {
                assert_eq!(
                    (report.left, report.fills, report.stalls),
                    (i64::from(budget), 0, 0)
                );
                false
            }
            other => panic!("{}: {other:?}", self.name),
        };
        if functions.is_some() {
            assert_eq!(report.native.calls, 1, "{}", self.name);
            assert_eq!(report.native.retired, report.retired, "{}", self.name);
            assert_eq!(report.native.step_inside, !retired, "{}", self.name);
        }
        self.check_lines(retired, b.fetched, b.data);
        actual.pc = b.pc;
        (retired, actual)
    }
}

// Use a new private sibling of this test executable. Never open a cache
// entry, take a user-supplied plan or reuse a directory left by a failure.
struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new() -> Self {
        let dir = std::env::current_exe()
            .unwrap()
            .with_extension(format!("probe-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!("removing word probe in {}: {error}", self.0.display());
            assert!(std::thread::panicking(), "private word probe left behind");
        }
    }
}

fn numbers<T: std::fmt::LowerHex>(values: &[T]) -> String {
    values.iter().map(|v| format!("0x{v:x}ULL,")).collect()
}

fn loaded(samples: &[Sample], wrong: usize) -> Vec<(bool, State)> {
    let mut plan = String::new();
    let mut header = String::new();
    let mut entries = Vec::new();
    let mut initial = String::new();
    for (index, sample) in samples
        .iter()
        .enumerate()
        .chain([(samples.len(), &samples[wrong])])
    {
        let state = sample.before;
        let pc = state.pc as u32;
        let mut word = sample.instruction();
        if index == samples.len() {
            // Deliberately compile SRL in place of SRA on the final call.
            assert_eq!(word, 0x0009_1043);
            word = 0x0009_1042;
        }
        let id = entries
            .iter()
            .position(|e| *e == (pc, word))
            .unwrap_or_else(|| {
                let id = entries.len();
                entries.push((pc, word));
                writeln!(plan, "{pc:08x} {word:08x}").unwrap();
                writeln!(header, "extern int F{id}(Ctx *);").unwrap();
                id
            });
        assert!(sample.program.len() <= (16384 - 0x400) / 4);
        writeln!(initial,
            "{{F{id}, {:#x}ULL, {{{}}}, {{{}}}, {:#x}ULL, {:#x}ULL, {}, {}, {}, (const u32[]){{{}}}, {}}},",
            state.pc, numbers(&state.r), numbers(&state.f), state.hi, state.lo,
            state.fcsr, u8::from(sample.cop1), sample.data()[1], numbers(&sample.program), sample.program.len()
        ).unwrap();
    }
    writeln!(header, "static const Sample samples[] = {{\n{initial}}};").unwrap();

    // Bind the linked F indices to exactly the functions we requested.
    let scratch = Scratch::new();
    let build = scratch.0.join("build");
    crate::compile::build(&plan, &build).unwrap();
    let mut dirs = fs::read_dir(&build).unwrap();
    let version = dirs.next().unwrap().unwrap();
    assert!(dirs.next().is_none());
    let dir = version.path();
    let profile = pinch64_hybrid_machine::Engine::Fast.timing_profile();
    assert_eq!(
        fs::read_to_string(dir.join("profile")).unwrap(),
        format!("{} {}\n", profile.name, profile.version)
    );
    let manifest = format!("{}\n{plan}", version.file_name().to_str().unwrap());
    let stem = sha256_hex(manifest.as_bytes());
    let library = format!("./{stem}.so");
    assert_eq!(
        fs::read_to_string(dir.join("index")).unwrap(),
        format!("{}\n{stem}\n", sha256_hex(plan.as_bytes()))
    );
    let digest = sha256_hex(&fs::read(dir.join(&library)).unwrap());
    assert_eq!(
        fs::read_to_string(dir.join(format!("{stem}.functions"))).unwrap(),
        format!("{manifest}{digest}\n")
    );

    // Link the library by a path containing a slash. Linux resolves that
    // exact relative path in the private build directory on each launch.
    fs::write(dir.join("samples.h"), header).unwrap();
    fs::write(dir.join("probe.c"), include_bytes!("word_probe.c")).unwrap();
    let status = Command::new("clang")
        .current_dir(&dir)
        .env("TMPDIR", ".")
        .args(["-O1", "-Wl,-z,now", "probe.c", &library, "-o", "probe"])
        .status()
        .unwrap();
    assert!(status.success(), "linking word probe: {status}");
    let result = Command::new(dir.join("probe"))
        .current_dir(&dir)
        .env_remove("LD_PRELOAD")
        .env_remove("LD_AUDIT")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "probe {}: {}",
        result.status,
        String::from_utf8_lossy(&result.stderr)
    );
    let text = String::from_utf8(result.stdout).unwrap();
    text.lines()
        .map(|row| {
            let mut fields = row
                .split_ascii_whitespace()
                .map(|s| u64::from_str_radix(s, 16).unwrap());
            let mut next = || fields.next().expect("missing probe field");
            let retired = match next() {
                0 => false,
                1 => true,
                n => panic!("invalid retirement count {n}"),
            };
            let state = State {
                pc: next(),
                hi: next(),
                lo: next(),
                fcsr: next().try_into().unwrap(),
                r: std::array::from_fn(|_| next()),
                f: std::array::from_fn(|_| next()),
            };
            assert!(fields.next().is_none());
            (retired, state)
        })
        .collect()
}

#[test]
fn interpreter_and_loaded_functions_observe_each_word() {
    let samples = samples();
    let wrong = samples
        .iter()
        .position(|s| s.name == "SRA full source")
        .unwrap();
    let mut native = loaded(&samples, wrong);
    assert_eq!(native.len(), samples.len() + 1);
    let negative = native.pop().unwrap();
    let correct = samples[wrong].expected.1;
    assert_eq!(correct.r[2], 0xffff_ffff_8000_0000);
    assert!(samples[wrong].compare("wrong shift", negative).is_err());
    let mut truncated = correct;
    truncated.r[2] = 0;
    assert_eq!(negative, (true, truncated), "wrong-shift control");
    println!("negative control: loaded SRL retired, rejected in place of SRA");

    for (case, actual) in samples.iter().zip(native) {
        case.compare("C2 base", case.run(false, None)).unwrap();
        case.compare("C2 single", case.run(true, None)).unwrap();
        case.compare("C2 loaded", actual).unwrap();
    }
}

#[test]
fn dispatch_observes_each_word_before_reference_fallback() {
    let samples = samples();
    let mut plan = String::new();
    for case in &samples {
        writeln!(
            plan,
            "{:08x} {:08x}",
            case.before.pc as u32,
            case.instruction()
        )
        .unwrap();
    }
    let code = Arc::new(Prepared::compile(&plan).unwrap());
    for case in &samples {
        case.compare("C2 dispatch", case.run(false, Some(&code)))
            .unwrap();
    }
}
