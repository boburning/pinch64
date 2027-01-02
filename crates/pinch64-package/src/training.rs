// SPDX-License-Identifier: GPL-3.0-or-later
//! Profile only the production graph and public cartridges. Rebuilds train
//! again from the selected source. No engine override or private path is input.

use crate::{build::Build, check, inputs::sha256, output, platform::Platform};
use anyhow::{Context, Result, ensure};
use regex::bytes::Regex;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};

const TRAINER: &[&str] = &[
    "-p",
    "pinch64-headless",
    "--features",
    "pinch64-headless/rdp,pinch64-headless/native-rsp,pinch64-headless/compiled-cpu,pinch64-headless/trainer",
];
const BINARY: &str = "pinch64-trainer";
const SCENE: &str = "crates/pinch64-headless/tests/fixtures/libdragon-training/training.z64";
const SCENE_FIELDS: u32 = 300;
const FIELDS: u32 = 45;
// The last name asks the processor for its features, once. Intel and AMD
// answer on different paths.
const EXCLUDE: &str = "cranelift|RandomState|init_get10init_inner";

type Graph = BTreeMap<String, BTreeSet<BTreeSet<String>>>;

fn parse(tree: &str) -> Result<Graph> {
    let mut nodes = Graph::new();
    for line in tree.lines().filter(|s| !s.is_empty()) {
        let (label, features) = line
            .strip_suffix(" (*)")
            .unwrap_or(line)
            .split_once('|')
            .context("missing target features")?;
        let features = features
            .split(',')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        nodes.entry(label.into()).or_default().insert(features);
    }
    ensure!(!nodes.is_empty(), "empty Cargo feature graph");
    Ok(nodes)
}

fn graph(build: &Build<'_>, args: &[&str]) -> Result<Graph> {
    // Exclude host copies. Their labels can mask target feature changes.
    parse(&output(
        build
            .command("cargo")
            .args(["tree", "--frozen"])
            .args(args)
            .args([
                "-e",
                "normal,no-proc-macro",
                "--target",
                build.platform.target(),
                "--prefix",
                "none",
                "-f",
                "{p}|{f}",
            ]),
    )?)
}

fn compatible(alone: &Graph, combined: &Graph) -> Result<()> {
    for (label, features) in alone {
        ensure!(
            combined.get(label) == Some(features),
            "training changes package crate features for {label}"
        );
    }
    Ok(())
}

pub(crate) fn features(
    build: &Build<'_>,
    args: &[&str],
) -> Result<BTreeMap<String, BTreeSet<String>>> {
    let alone = graph(build, args)?;
    compatible(&alone, &graph(build, &[args, TRAINER].concat())?)?;
    let mut names = BTreeMap::<String, BTreeSet<String>>::new();
    for (label, variants) in alone {
        let name = label
            .split_whitespace()
            .next()
            .context("missing crate name")?;
        names
            .entry(name.to_owned())
            .or_default()
            .extend(variants.into_iter().flatten());
    }
    Ok(names)
}

fn filter_profile(input: &[u8]) -> Result<Vec<u8>> {
    // Generated RSP targets have no symbol. Allocator reuse changes which
    // addresses are grouped. Retain every named row and the original newlines.
    let sites = Regex::new(r"(?m-u)^([0-9]+)(\r?\n)((?:[^\r\n]+:[0-9]+\r?\n)+)")?;
    let mut data = Vec::with_capacity(input.len());
    let mut offset = 0;
    for site in sites.captures_iter(input) {
        let full = site.get(0).unwrap();
        let rows = site[3].split_inclusive(|c| *c == b'\n');
        let kept: Vec<_> = rows
            .clone()
            .filter(|row| !row.starts_with(b"** External Symbol **:"))
            .collect();
        let count = rows.count();
        if kept.len() != count {
            ensure!(
                std::str::from_utf8(&site[1])?.parse::<usize>()? == count,
                "unexpected call target count"
            );
            data.extend_from_slice(&input[offset..full.start()]);
            write!(data, "{}", kept.len())?;
            data.extend_from_slice(&site[2]);
            for row in kept {
                data.extend_from_slice(row);
            }
            offset = full.end();
        }
    }
    data.extend_from_slice(&input[offset..]);
    ensure!(
        memchr::memmem::find(&data, b"** External Symbol **").is_none(),
        "unexpected call targets in training profile"
    );
    // The workload intentionally exercises only a subset of games. Do not
    // optimize functions it never entered for size.
    let unentered = Regex::new(concat!(
        r"(?m-u)^[^#\r\n][^\r\n]*\r?\n# Func Hash:\r?\n[0-9]+\r?\n# Num Counters:\r?\n[0-9]+\r?\n",
        r"# Counter Values:\r?\n(?:0\r?\n)+(?:#[^\r\n]*\r?\n(?:[^\r\n]+\r?\n)*)?\r?\n"
    ))?;
    Ok(unentered.replace_all(&data, &b""[..]).into_owned())
}

fn training_command<'a>(graph: &[&'a str]) -> Vec<&'a str> {
    // Cargo resolves features for every selected package, then builds only
    // the explicitly named binary. Never instrument the player's UI.
    [graph, TRAINER, &["--bin", BINARY]].concat()
}

fn trainer(dir: &Path, platform: Platform) -> Result<PathBuf> {
    let mut trainer = dir.join("release").join(BINARY);
    if platform == Platform::Windows {
        trainer.set_extension("exe");
    }
    ensure!(
        trainer.is_file(),
        "the training build wrote no headless trainer"
    );
    Ok(trainer)
}

fn clean(build: &Build<'_>, program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = build.command(program);
    for key in build.vars.keys() {
        let name = key.to_string_lossy().to_uppercase();
        if name.starts_with("PINCH64_") || name == "LLVM_PROFILE_FILE" {
            cmd.env_remove(key);
        }
    }
    cmd
}

fn rustflag(build: &Build<'_>, flag: &str) -> (&'static str, String) {
    let encoded = build.get("CARGO_ENCODED_RUSTFLAGS", "");
    if !encoded.is_empty() {
        ("CARGO_ENCODED_RUSTFLAGS", format!("{encoded}\x1f{flag}"))
    } else {
        (
            "RUSTFLAGS",
            format!("{} {flag}", build.get("RUSTFLAGS", ""))
                .trim_start()
                .to_owned(),
        )
    }
}

fn cartridges(build: &Build<'_>, images: &Path) -> Result<Vec<String>> {
    // Invoke the generator in the *selected* tree, including on the offline
    // rebuild. A different checkout can have a different public fixture set.
    output(
        clean(build, "cargo")
            .args(["run", "--quiet", "--frozen", "-p", "pinch64-fixtures", "--"])
            .arg(images),
    )?;
    let mut inputs = Vec::new();
    for entry in fs::read_dir(images)? {
        let item = entry?;
        if item.file_type()?.is_file() && item.path().extension().is_some_and(|s| s == "z64") {
            inputs.push(
                item.file_name()
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("invalid fixture name"))?,
            );
        }
    }
    inputs.sort();
    ensure!(
        !inputs.is_empty() && !inputs.iter().any(|n| n == "training.z64"),
        "unexpected public training fixture set"
    );
    fs::copy(build.source.join(SCENE), images.join("training.z64"))?;
    inputs.push("training.z64".into());
    Ok(inputs)
}

fn runs(inputs: &[String]) -> impl Iterator<Item = (&str, &'static str, u32)> {
    inputs.iter().flat_map(|name| {
        let fields = if name == "training.z64" {
            SCENE_FIELDS
        } else {
            FIELDS
        };
        ["fast", "exact"].map(move |engine| (name.as_str(), engine, fields))
    })
}

pub(crate) fn describe(args: &[&str]) -> String {
    let display = args
        .iter()
        .map(|arg| {
            if arg.contains('"') {
                format!("'{arg}'")
            } else {
                arg.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    format!("cargo {display}")
}

pub(crate) fn train(build: &mut Build<'_>, args: &[&str]) -> Result<Value> {
    let sysroot = output(build.command("rustc").args(["--print", "sysroot"]))?;
    let tool = Path::new(sysroot.trim())
        .join("lib/rustlib")
        .join(build.platform.target())
        .join("bin")
        .join(if build.platform == Platform::Windows {
            "llvm-profdata.exe"
        } else {
            "llvm-profdata"
        });
    ensure!(
        tool.is_file(),
        "profile-guided builds need rustup component add llvm-tools-preview"
    );
    let target = build.work.join("pgo-target");
    let raw = build.work.join("pgo-raw");
    let images = build.work.join("pgo-images");
    fs::create_dir(&raw)?;
    let combined = training_command(args);
    let (key, flags) = rustflag(build, &format!("-Cprofile-generate={}", raw.display()));
    check(
        clean(build, "cargo")
            .args(&combined)
            .env("CARGO_TARGET_DIR", &target)
            .env("CARGO_BUILD_BUILD_DIR", &target)
            .env(key, flags),
    )?;
    let program = trainer(&target, build.platform)?;
    let inputs = cartridges(build, &images)?;
    let mut profiles = Vec::new();
    for (name, engine, fields) in runs(&inputs) {
        let stem = name.strip_suffix(".z64").context("invalid training name")?;
        let profile = raw.join(format!("{stem}-{engine}.profraw"));
        // Argument parsing counts depend on input path length. Use only the
        // basename so both builds observe the exact same arguments.
        let mut cmd = clean(build, &program);
        cmd.current_dir(&images)
            .env("LLVM_PROFILE_FILE", &profile)
            .args(["cartridge", "run", "--format", "json", "--discard-draws"]);
        if engine == "fast" {
            cmd.arg("--fast");
            if name == "training.z64" {
                cmd.args(["--compile-cpu", "check"]);
            }
        }
        let report = output(cmd.arg("--fields").arg(fields.to_string()).args([
            "--memory",
            "0:4194304",
            name,
        ]))?;
        ensure!(
            profile.is_file(),
            "training wrote no {engine} profile for {name}"
        );
        if name == "training.z64" {
            let data: Value = serde_json::from_str(&report)?;
            ensure!(
                data.as_object()
                    .is_some_and(|scene| match scene.get("engine") {
                        None => engine == "exact",
                        Some(value) => value == engine,
                    }),
                "training scene did not run on the {engine} engine"
            );
            let compiled = data["cpu_compilation"]["instructions"].as_u64();
            ensure!(
                (engine == "fast") == (compiled > Some(0)),
                "unexpected CPU compilation in training on the {engine} engine"
            );
        }
        profiles.push(profile);
    }
    let text = build.work.join("training.proftext");
    let merged = build.work.join("training.profdata");
    // Indexed profiles also contain path-dependent build IDs. Use the
    // single-threaded text representation when recording the training digest.
    check(
        clean(build, &tool)
            .args(["merge", "--text", "--num-threads=1"])
            .arg(format!("--no-function={EXCLUDE}"))
            .arg("-o")
            .arg(&text)
            .args(profiles),
    )?;
    fs::write(&text, filter_profile(&fs::read(&text)?)?)?;
    check(
        clean(build, &tool)
            .arg("merge")
            .arg("-o")
            .arg(&merged)
            .arg(&text),
    )?;
    let version = output(clean(build, &tool).arg("--version"))?;
    let version = version
        .lines()
        .find(|s| s.contains("LLVM version"))
        .unwrap_or("unknown")
        .trim();
    for tree in [target, raw] {
        fs::remove_dir_all(tree)?;
    }
    let (key, flags) = rustflag(build, &format!("-Cprofile-use={}", merged.display()));
    build.set(key, flags);
    Ok(
        json!({"inputs":inputs,"engines":["fast","exact"],"fields":FIELDS,"scene_fields":SCENE_FIELDS,
        "excluded":EXCLUDE,"trainer":describe(&combined),"llvm_profdata":version,"profile_text_sha256":sha256(&text)?}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn train_only_the_named_diagnostic_in_the_full_target_graph() -> Result<()> {
        let command = training_command(&crate::player::graph());
        assert_eq!(
            describe(&command),
            concat!(
                "cargo build --locked --release -p pinch64-slint --no-default-features --features player ",
                "-p pinch64-headless --features pinch64-headless/rdp,pinch64-headless/native-rsp,pinch64-headless/compiled-cpu,pinch64-headless/trainer ",
                "--bin pinch64-trainer"
            )
        );
        let dir = tempfile::tempdir()?;
        let out = dir.path().join("release");
        fs::create_dir(&out)?;
        fs::write(out.join("pinch64"), b"wrong binary")?;
        for (platform, suffix) in [(Platform::Linux, ""), (Platform::Windows, ".exe")] {
            assert!(trainer(dir.path(), platform).is_err());
            let expected = out.join(format!("pinch64-trainer{suffix}"));
            fs::write(&expected, b"trainer")?;
            assert_eq!(trainer(dir.path(), platform)?, expected);
        }
        Ok(())
    }

    #[test]
    fn target_variants_must_survive_feature_unification() -> Result<()> {
        let alone = parse("core v1|a,b\ncore v1|a (*)\n")?;
        compatible(&alone, &parse("core v1|a\ncore v1|b,a\ntrainer v1|a\n")?)?;
        assert!(compatible(&alone, &parse("core v1|a,b\ntrainer v1|a\n")?).is_err());
        Ok(())
    }

    #[test]
    fn public_cartridges_have_fixed_order_fields_and_engines() {
        let inputs = ["a.z64".into(), "b.z64".into(), "training.z64".into()];
        assert_eq!(
            runs(&inputs).collect::<Vec<_>>(),
            [
                ("a.z64", "fast", 45),
                ("a.z64", "exact", 45),
                ("b.z64", "fast", 45),
                ("b.z64", "exact", 45),
                ("training.z64", "fast", 300),
                ("training.z64", "exact", 300)
            ]
        );
    }

    #[test]
    fn generated_addresses_and_unentered_functions_are_the_only_discarded_records() -> Result<()> {
        let header = "# IR level Instrumentation Flag\n:ir\n";
        let cold = "cold\n# Func Hash:\n7\n# Num Counters:\n2\n# Counter Values:\n0\n0\n\n";
        let hot = "run\n# Func Hash:\n7\n# Num Counters:\n2\n# Counter Values:\n0\n3\n# Num Value Kinds:\n1\n# ValueKind = IPVK_IndirectCallTarget:\n0\n# NumValueSites:\n3\n";
        let tail = "2\nfile.rs:named:5\nother:1\n0\n\n";
        for site in [
            "3\nnamed:70\n** External Symbol **:12\n** External Symbol **:8\n",
            "2\nnamed:70\n** External Symbol **:20\n",
        ] {
            for eol in ["\n", "\r\n"] {
                let source = format!("{header}{cold}{hot}{site}{tail}{cold}").replace('\n', eol);
                let expected = format!("{header}{hot}1\nnamed:70\n{tail}").replace('\n', eol);
                assert_eq!(filter_profile(source.as_bytes())?, expected.as_bytes());
            }
        }
        for broken in [
            "4\nnamed:70\n** External Symbol **:20\n",
            "** External Symbol **:3\n",
        ] {
            assert!(filter_profile(broken.as_bytes()).is_err());
        }
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "training_tests.rs"]
mod commands;
