// SPDX-License-Identifier: GPL-3.0-or-later

//! Build fresh libraries from a plan. There is no cache lookup or loader.

use crate::native::Function;
use pinch64_host::sha256_hex;
use serde::Serialize;
use std::collections::HashSet;
use std::fs;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;
use std::process::Command;

const HEADERS: [(&str, &str); 2] = [
    ("sem.h", include_str!("../csrc/sem.h")),
    ("native.h", include_str!("../csrc/native.h")),
];
const FLAGS: [&str; 8] = [
    "-O1",
    "-march=x86-64-v2",
    "-ffp-contract=off",
    "-fno-math-errno",
    "-fno-strict-aliasing",
    "-fPIC",
    "-shared",
    "-Wl,-z,defs",
];
/// Words of code per compiler invocation, keeping each function part whole.
const BATCH_WORDS: usize = 8000;

#[derive(Default, Serialize)]
pub(crate) struct Built {
    functions: usize,
    words: usize,
    /// Functions not wholly within KSEG0, left to the interpreter.
    mapped_memory: usize,
    libraries: usize,
}

pub(crate) fn build(plan: &str, output: &Path) -> io::Result<Built> {
    let mut built = Built::default();
    let mut parts = Vec::new();
    for (index, line) in plan.lines().enumerate() {
        let function = Function::from_line(line)
            .ok_or_else(|| io::Error::other(format!("invalid plan on line {}", index + 1)))?;
        if !function.in_kseg0() {
            built.mapped_memory += 1;
            continue;
        }
        built.functions += 1;
        built.words += function.len();
        parts.extend(function.split());
    }
    if parts.is_empty() {
        return Err(io::Error::other("no functions in KSEG0"));
    }

    // A previous build, even an incomplete one, is never an input.
    fs::DirBuilder::new()
        .mode(0o700)
        .create(output)
        .map_err(|err| io::Error::new(err.kind(), format!("{}: {err}", output.display())))?;
    let version = version()?;
    let directory = output.join(&version);
    fs::create_dir(&directory)?;
    for (name, text) in HEADERS {
        fs::write(directory.join(name), text)?;
    }
    // Distinct overlays can have identical parts after splitting. Keep the
    // first occurrence of each address, words and relocation masks in plan
    // order, so a repeated batch cannot overwrite a library or repeat a stem.
    let mut seen = HashSet::new();
    let mut stems = Vec::new();
    let mut batch = Vec::new();
    let mut words = 0;
    for part in &parts {
        if !seen.insert(part) {
            continue;
        }
        if words + part.len() > BATCH_WORDS {
            stems.push(compile(&directory, &version, &batch)?);
            batch.clear();
            words = 0;
        }
        batch.push(part);
        words += part.len();
    }
    stems.push(compile(&directory, &version, &batch)?);
    stems.sort_unstable();
    built.libraries = stems.len();

    // Only a complete build has an index. The plan includes skipped functions too.
    let index = format!("{}\n{}\n", sha256_hex(plan.as_bytes()), stems.join("\n"));
    fs::write(directory.join("index.tmp"), index)?;
    fs::rename(directory.join("index.tmp"), directory.join("index"))?;
    Ok(built)
}

/// Include the compiler, flags and generator with the instruction semantics.
fn version() -> io::Result<String> {
    let compiler = Command::new("clang")
        .arg("--version")
        .output()
        .map_err(|error| io::Error::other(format!("clang --version: {error}")))?;
    if !compiler.status.success() || compiler.stdout.is_empty() {
        return Err(io::Error::other("clang --version failed"));
    }
    let mut inputs = compiler.stdout;
    inputs.extend(FLAGS.join(" ").as_bytes());
    for (_, header) in HEADERS {
        inputs.extend(header.as_bytes());
    }
    inputs.extend(include_bytes!("native.rs"));
    inputs.extend(include_bytes!("region.rs"));
    inputs.extend(include_bytes!("compile.rs"));
    Ok(sha256_hex(&inputs))
}

fn compile(directory: &Path, version: &str, batch: &[&Function]) -> io::Result<String> {
    let mut manifest = format!("{version}\n");
    let mut source = String::from("#include \"native.h\"\n");
    for (index, function) in batch.iter().enumerate() {
        manifest.push_str(&function.to_line());
        manifest.push('\n');
        function.write_c(&format!("F{index}"), &mut source);
    }

    // Keep guest words and compiler temporaries private. Pass no user-supplied
    // path or plan text as a compiler argument.
    fs::write(directory.join("batch.c"), source)?;
    let status = Command::new("clang")
        .current_dir(directory)
        .env("TMPDIR", ".")
        .args(FLAGS)
        .args(["-o", "batch.tmp", "batch.c", "-lm"])
        .status()?;
    if !status.success() {
        return Err(io::Error::other(format!("clang failed with {status}")));
    }
    let object = directory.join("batch.tmp");
    let bound = sha256_hex(&fs::read(&object)?);
    let name = sha256_hex(manifest.as_bytes());
    fs::remove_file(directory.join("batch.c"))?;
    fs::rename(object, directory.join(format!("{name}.so")))?;
    fs::write(
        directory.join(format!("{name}.functions")),
        format!("{manifest}{bound}\n"),
    )?;
    Ok(name)
}
