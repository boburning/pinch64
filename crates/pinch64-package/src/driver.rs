// SPDX-License-Identifier: GPL-3.0-or-later
//! Offline, native Vulkan qualification kit. Cargo identifies every executable.
//! The selected integration tests and example must link the same renderer.

use crate::{
    EXPORT,
    build::{self, Build},
    check,
    inputs::{field, sha256},
    notices, output,
    platform::Platform,
    release::is_digest,
    runtime::{self, desktop},
    source::Revision,
    stage::Stage,
};
use anyhow::{Context, Result, ensure};
use pinch64_ci::WEB;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const PACKAGE: &str = "pinch64-rdp";
const EXAMPLE: &str = "driver-check";
const LIST: &str = "crates/pinch64-rdp/examples/driver-check/fixtures.json";
const SOURCE: &str = "PINCH64_RDP_SOURCE";
const BANK: &str = "PINCH64_RDP_SHADER_BANK";

#[derive(clap::Args)]
pub struct Driver {
    /// New destination for the standalone archive.
    #[arg(long)]
    out: PathBuf,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Case {
    binary: String,
    test: String,
    expectation: String,
    renderers: usize,
}

fn identifier(word: &str) -> bool {
    let mut chars = word.chars();
    chars
        .next()
        .is_some_and(|c| c == '_' || c.is_ascii_alphabetic())
        && chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
}

fn selection(data: &[u8]) -> Result<Vec<Case>> {
    let cases: Vec<Case> = serde_json::from_slice(data)?;
    ensure!(!cases.is_empty(), "no driver fixtures");
    let mut seen = BTreeSet::new();
    for case in &cases {
        ensure!(
            identifier(&case.binary)
                && identifier(&case.test)
                && !case.expectation.trim().is_empty()
                && case.renderers > 0
                && seen.insert((&case.binary, &case.test)),
            "invalid or duplicate fixture {}::{}",
            case.binary,
            case.test
        );
    }
    Ok(cases)
}

struct Binaries {
    paths: BTreeMap<String, PathBuf>,
    digests: BTreeMap<String, String>,
}

fn artifacts(lines: &str, kind: &str, expected: BTreeSet<&str>) -> Result<Binaries> {
    let mut paths = BTreeMap::new();
    let mut digests = BTreeMap::new();
    for line in lines.lines() {
        let message: Value = serde_json::from_str(line)?;
        match field(&message, "reason")? {
            "build-script-executed" => {
                let env: Vec<(String, String)> = serde_json::from_value(message["env"].clone())?;
                for (key, value) in env {
                    if matches!(key.as_str(), SOURCE | BANK) {
                        ensure!(is_digest(&value), "invalid {key}");
                        if let Some(previous) = digests.insert(key, value.clone()) {
                            ensure!(previous == value, "different renderer inputs in one build");
                        }
                    }
                }
            }
            "compiler-artifact" if !message["executable"].is_null() => {
                let target = &message["target"];
                let name = field(target, "name")?;
                let path = PathBuf::from(field(&message, "executable")?);
                ensure!(
                    target["kind"] == json!([kind])
                        && message["profile"]["test"] == (kind == "test")
                        && expected.contains(name)
                        && paths.insert(name.to_owned(), path).is_none(),
                    "unexpected Cargo executable {name}"
                );
            }
            _ => {}
        }
    }
    ensure!(
        paths.len() == expected.len() && digests.len() == 2,
        "expected {expected:?} and renderer digests, found {:?}",
        paths.keys()
    );
    Ok(Binaries { paths, digests })
}

fn listed(case: &Case, all: &str, ignored: &str) -> Result<()> {
    let line = format!("{}: test", case.test);
    ensure!(
        all.lines().filter(|s| *s == line).count() == 1 && !ignored.lines().any(|s| s == line),
        "missing or ignored fixture in {}: {line}",
        case.binary
    );
    Ok(())
}

fn licenses(build: &Build<'_>, stage: &Stage, packages: &[Value]) -> Result<String> {
    let rev = build.revision;
    notices::workspace(build, stage, "LICENSE")?;
    // Test and report dependencies are shipped too.
    let linked = notices::linked(build, packages, &["-p", PACKAGE], true)?;
    let data = notices::collect(build, stage, &linked)?;
    let mut body = format!(
        "# Pinch64 driver qualification\n\n\
        Pinch64 is GPL-3.0-or-later. See LICENSE and COPYING.md.\n\
        Source {WEB}/tree/{}\nRenderer {EXPORT}/tree/{}\n\
        Renderer patches and shader generation records are in crates/pinch64-rdp.\n\
        Additional permission notices are in licenses/pinch64-core/ and licenses/pinch64-host/.\n\n{}{}",
        rev.commit,
        rev.renderer,
        notices::TABLE,
        data.rows
    );
    if build.platform == Platform::Windows {
        body.push_str(
            "\nThe Microsoft Visual C++ DLLs use Visual Studio redistribution terms.\n\
            See MANIFEST.json for the runtime version, direct imports and hashes.\n",
        );
    }
    stage.put("THIRD_PARTY.md", body)?;
    Ok(data.rustc)
}

fn stage_binaries(build: &Build<'_>, stage: &Stage, roots: &desktop::Roots) -> Result<Value> {
    let rev = build.revision;
    let platform = build.platform;
    let cases = selection(&fs::read(build.source.join(LIST))?)?;
    let names: BTreeSet<_> = cases.iter().map(|case| case.binary.as_str()).collect();
    let flags = [
        "--locked",
        "--offline",
        "--release",
        "-p",
        PACKAGE,
        "--message-format=json-render-diagnostics",
    ];
    let mut tests = vec!["cargo", "test", "--no-run"];
    tests.extend(flags);
    for &binary in &names {
        tests.extend(["--test", binary]);
    }
    let mut runner = vec!["cargo", "build"];
    runner.extend(flags);
    runner.extend(["--example", EXAMPLE]);
    let compile = |args: &[&str]| output(build.command(args[0]).args(&args[1..]));
    let mut binaries = artifacts(&compile(&tests)?, "test", names.clone())?;
    let example = artifacts(&compile(&runner)?, "example", BTreeSet::from([EXAMPLE]))?;
    ensure!(
        binaries.digests == example.digests,
        "different renderer inputs in driver and fixtures"
    );
    binaries.paths.extend(example.paths);
    let mut info = json!({
        "format":"pinch64-driver-package/v1", "target":platform.target(), "commit":rev.commit,
        "parallel_rdp_export":rev.renderer, "native_source_sha256":binaries.digests[SOURCE],
        "shader_bank_sha256":binaries.digests[BANK], "cargo_lock_sha256":sha256(&build.source.join("Cargo.lock"))?,
        "source_date_epoch":rev.epoch, "cargo":build.version("cargo")?, "commands":[tests,runner],
        "contract":"standalone native 1x, direct fixtures, reference CPU held at pending RDP output for guest tests",
        "fixtures":cases,"runtime_floor":{}
    });
    let suffix = if platform == Platform::Windows {
        desktop::install(stage, &mut info)?;
        ".exe"
    } else {
        info["cc"] = json!(build.version("cc")?);
        info["cxx"] = json!(build.version("c++")?);
        ""
    };
    for (name, path) in binaries.paths {
        let bytes = fs::read(&path)?;
        desktop::check_paths(&bytes, platform, roots)?;
        let file = format!("{name}{suffix}");
        stage.put(&file, &bytes)?;
        stage.executable(&file)?;
        let floor = runtime::floor(platform, &path)?;
        desktop::imports(stage, platform, &floor)?;
        info["runtime_floor"][&file] = floor;
    }
    for binary in names {
        let mut list = Command::new(stage.path.join(format!("{binary}{suffix}")));
        list.current_dir(&stage.path)
            .args(["--list", "--format", "terse"]);
        let all = output(&mut list)?;
        let ignored = output(list.arg("--ignored"))?;
        for case in cases.iter().filter(|c| c.binary == binary) {
            listed(case, &all, &ignored)?;
        }
    }
    Ok(info)
}

impl Driver {
    pub fn run(self) -> Result<()> {
        crate::interrupt::listen()?;
        let repo = build::repo()?;
        let rev = Revision::resolve(&repo, "HEAD")?;
        check(Command::new("git").current_dir(&repo).args([
            "diff",
            "--quiet",
            "--no-ext-diff",
            &rev.commit,
            "--",
            "Cargo.toml",
            "Cargo.lock",
            "crates/pinch64-package",
        ]))
        .context("build with the packaging recipe from the selected commit")?;
        ensure!(!self.out.try_exists()?, "use a new output directory");
        let (_tmp, work) = build::new_work("p64-kit-")?;
        rev.export(&work.join("src"))?;
        let mut build = Build::new(&rev, &work, false, true)?;
        build.set("CARGO_NET_OFFLINE", "true");
        build.set("PINCH64_DRIVER_COMMIT", &rev.commit);
        let platform = build.platform;
        let packages = build.metadata(&["--offline", "--filter-platform", platform.target()])?;
        let roots = desktop::maps(&mut build, &packages, "serde", &[])?;
        let stage = Stage::new(work.join("stage"))?;
        let mut info = stage_binaries(&build, &stage, &roots)?;
        info["rustc"] = json!(licenses(&build, &stage, &packages)?);
        stage.copy(&build.source.join("tools/package/DRIVER.md"), "README.md")?;
        info["files"] = stage.inventory()?;
        stage.manifest(&info)?;
        let ext = if platform == Platform::Windows {
            "zip"
        } else {
            "tar.gz"
        };
        let name = format!(
            "pinch64-driver-{}-x86_64-{}.{ext}",
            platform.os(),
            &rev.commit[..12]
        );
        let archive = work.join(&name);
        stage.pack(&archive, rev.epoch)?;
        fs::create_dir_all(self.out.parent().unwrap_or_else(|| Path::new(".")))?;
        fs::create_dir(&self.out)?;
        let out = self.out.join(&name);
        fs::copy(&archive, &out)?;
        println!("{}  {name}", sha256(&out)?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn committed_fixture_list_is_bounded_but_cannot_escape_the_stage() -> Result<()> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let cases = selection(&fs::read(root.join(LIST))?)?;
        assert_eq!(cases.len(), 10);
        assert_eq!(
            cases
                .iter()
                .map(|c| c.binary.as_str())
                .collect::<BTreeSet<_>>(),
            BTreeSet::from([
                "texture",
                "blend_depth",
                "coverage",
                "guest_submission",
                "vi_scanout",
                "vi_filters"
            ])
        );
        for case in &cases {
            let path = root.join(format!("crates/pinch64-rdp/tests/{}.rs", case.binary));
            assert!(fs::read_to_string(path)?.contains(&format!("fn {}()", case.test)));
        }
        let mut bad = json!([cases[0]]);
        bad[0]["binary"] = json!("../other");
        for invalid in [json!([]), json!([cases[0], cases[0]]), bad] {
            assert!(selection(&serde_json::to_vec(&invalid)?).is_err());
        }
        Ok(())
    }

    #[test]
    fn test_must_be_listed_once_and_runnable() -> Result<()> {
        let case = Case {
            binary: "texture".into(),
            test: "tile".into(),
            expectation: "test".into(),
            renderers: 1,
        };
        let line = "tile: test\n";
        listed(&case, line, "")?;
        for (all, ignored) in [
            ("", ""),
            (line, line),
            ("tile_other: test\n", ""),
            ("tile: test\ntile: test\n", ""),
        ] {
            assert!(listed(&case, all, ignored).is_err());
        }
        Ok(())
    }

    #[test]
    fn cargo_must_report_both_renderer_inputs_and_exact_executables() -> Result<()> {
        let script = json!({"reason":"build-script-executed","env":[[SOURCE,"a".repeat(64)],[BANK,"b".repeat(64)]]});
        let artifact = json!({"reason":"compiler-artifact","executable":"/tmp/build/hash/texture-hash",
            "target":{"kind":["test"],"name":"texture"},"profile":{"test":true}});
        let lines = format!("{script}\n{artifact}");
        let parse = |lines: &str| artifacts(lines, "test", BTreeSet::from(["texture"]));
        assert!(parse(&lines)?.paths["texture"].ends_with("texture-hash"));
        for bad in [
            script.to_string(),
            artifact.to_string(),
            format!("{lines}\n{artifact}"),
            lines.replace("texture", "coverage"),
            lines.replace("[\"test\"]", "[\"example\"]"),
            lines.replace(&"a".repeat(64), "x"),
            format!(
                "{lines}\n{}",
                script.to_string().replace(&"a".repeat(64), &"d".repeat(64))
            ),
        ] {
            assert!(parse(&bad).is_err());
        }
        Ok(())
    }
}
