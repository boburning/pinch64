// SPDX-License-Identifier: GPL-3.0-or-later

//! Export fresh libraries from a plan, or prepare code for this process.
//! Only the private build performed by `Prepared::compile` can reach the loader.

pub use crate::ffi::loader::Prepared;
use crate::native::Function;
pub use crate::region::most as max_stalls;
use rustix::fs::OFlags;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(test)]
mod tests;

// Keep the artifact tied to the same profile as the interpreted machine.
// The cross-engine word probe checks this against Engine::Fast.
const PROFILE: &str = "fast 2\n";

fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(out, "{byte:02x}").unwrap();
    }
    out
}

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
pub struct Built {
    functions: usize,
    words: usize,
    /// Functions not wholly within KSEG0, left to the interpreter.
    mapped_memory: usize,
    libraries: usize,
}

/// Export only. An existing directory, even one this process wrote, is
/// never an input to the compiler or loader.
pub fn build(plan: &str, output: &Path) -> io::Result<Built> {
    Ok(write(plan, output)?.built)
}

// The identity comes from generation and Clang, before publication on disk.
// Do not reconstruct it by parsing the directory to be verified.
struct Build {
    directory: PathBuf,
    index: String,
    batches: Vec<Batch>,
    built: Built,
}

struct Batch {
    name: String,
    binding: String,
    manifest: String,
    functions: Vec<Function>,
    digest: String,
    bytes: usize,
}

fn write(plan: &str, output: &Path) -> io::Result<Build> {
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
    fs::write(directory.join("profile"), PROFILE)?;
    for (name, text) in HEADERS {
        fs::write(directory.join(name), text)?;
    }
    // Distinct overlays can have identical parts after splitting. Keep the
    // first occurrence of each address, words and relocation masks in plan
    // order, so a repeated batch cannot overwrite a library or repeat a stem.
    let mut seen = HashSet::new();
    let mut batches = Vec::new();
    let mut batch = Vec::new();
    let mut words = 0;
    for part in &parts {
        if !seen.insert(part) {
            continue;
        }
        if words + part.len() > BATCH_WORDS {
            batches.push(compile(&directory, &version, std::mem::take(&mut batch))?);
            words = 0;
        }
        batch.push(part.clone());
        words += part.len();
    }
    batches.push(compile(&directory, &version, batch)?);
    let mut stems: Vec<_> = batches.iter().map(|batch| batch.name.as_str()).collect();
    stems.sort_unstable();
    built.libraries = stems.len();

    // Only a complete build has an index. The plan includes skipped functions too.
    let index = format!("{}\n{}\n", sha256_hex(plan.as_bytes()), stems.join("\n"));
    fs::write(directory.join("index.tmp"), &index)?;
    fs::rename(directory.join("index.tmp"), directory.join("index"))?;
    Ok(Build {
        directory,
        index,
        batches,
        built,
    })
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
    inputs.extend(PROFILE.as_bytes());
    inputs.extend(FLAGS.join(" ").as_bytes());
    for (_, header) in HEADERS {
        inputs.extend(header.as_bytes());
    }
    inputs.extend(include_bytes!("native.rs"));
    inputs.extend(include_bytes!("region.rs"));
    inputs.extend(include_bytes!("compile.rs"));
    Ok(sha256_hex(&inputs))
}

fn compile(directory: &Path, version: &str, batch: Vec<Function>) -> io::Result<Batch> {
    let mut manifest = format!("{version}\n");
    let mut source = String::from("#include \"native.h\"\n");
    for (index, function) in batch.iter().enumerate() {
        manifest.push_str(&function.to_line());
        manifest.push('\n');
        function.write_c(&format!("F{index}"), &mut source);
    }

    // An in-process marker distinguishes even two builds of the same
    // plan. It is host bookkeeping only and never enters guest state.
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
    let name = sha256_hex(manifest.as_bytes());
    let binding = format!("pinch64_{name}_{serial}");
    source.push_str(&format!("const unsigned char {binding} = 1;\n"));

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
    let bytes = fs::read(&object)?;
    let digest = sha256_hex(&bytes);
    fs::remove_file(directory.join("batch.c"))?;
    fs::rename(object, directory.join(format!("{name}.so")))?;
    manifest.push_str(&digest);
    manifest.push('\n');
    fs::write(directory.join(format!("{name}.functions")), &manifest)?;
    Ok(Batch {
        name,
        binding,
        manifest,
        functions: batch,
        digest,
        bytes: bytes.len(),
    })
}

/// Only this module can construct a verified object. The loader gets the
/// actual checked bytes, never a path to open again.
pub(crate) struct Verified {
    binding: String,
    functions: Vec<Function>,
    code: Vec<u8>,
}

impl Verified {
    pub(crate) fn into_parts(self) -> (String, Vec<Function>, Vec<u8>) {
        (self.binding, self.functions, self.code)
    }
}

fn read(path: &Path, bytes: usize) -> io::Result<Vec<u8>> {
    let file = fs::File::options()
        .read(true)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() != bytes as u64 {
        return Err(io::Error::other("missing or changed native build output"));
    }
    let mut content = Vec::new();
    file.take(bytes as u64 + 1).read_to_end(&mut content)?;
    Ok(content)
}

impl Build {
    fn verify(self) -> io::Result<Vec<Verified>> {
        let mut checked = Vec::new();
        let check = |name: &str, text: &str| -> io::Result<()> {
            if read(&self.directory.join(name), text.len())? != text.as_bytes() {
                return Err(io::Error::other("changed native build record"));
            }
            Ok(())
        };
        check("index", &self.index)?;
        check("profile", PROFILE)?;
        for batch in self.batches {
            check(&format!("{}.functions", batch.name), &batch.manifest)?;
            let code = read(
                &self.directory.join(format!("{}.so", batch.name)),
                batch.bytes,
            )?;
            if sha256_hex(&code) != batch.digest {
                return Err(io::Error::other("changed native library"));
            }
            checked.push(Verified {
                binding: batch.binding,
                functions: batch.functions,
                code,
            });
        }
        Ok(checked)
    }
}

pub(crate) fn verified(plan: &str) -> io::Result<Vec<Verified>> {
    if !crate::ffi::loader::supported() {
        return Err(io::Error::other("native functions require x86-64-v2"));
    }
    crate::ffi::check_layout();
    let work = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let result = write(plan, &work.path().join("build")).and_then(Build::verify);
    work.close()?;
    result
}
