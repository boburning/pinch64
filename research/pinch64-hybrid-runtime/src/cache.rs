// SPDX-License-Identifier: GPL-3.0-or-later

//! Compiled libraries on disk. A manifest says which guest code its library
//! was compiled from, and code that matches the manifest runs the library. So
//! neither is used unless the manifest is whole and names this very library.

use std::ffi::{CStr, CString, c_void};
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

pub(crate) fn digest(bytes: &[u8]) -> u64 {
    let hash = Sha256::digest(bytes);
    u64::from_be_bytes(hash[..8].try_into().expect("eight bytes"))
}

pub(crate) struct Library(*mut c_void);

impl Library {
    pub(crate) fn symbol(&self, name: &CStr) -> Option<*mut c_void> {
        // SAFETY: the library is open and stays so.
        let symbol = unsafe { libc::dlsym(self.0, name.as_ptr()) };
        (!symbol.is_null()).then_some(symbol)
    }
}

/// The stems of all manifests with this extension, in a fixed order.
pub(crate) fn stems(directory: &Path, extension: &str) -> Vec<PathBuf> {
    let mut stems: Vec<PathBuf> = std::fs::read_dir(directory)
        .expect("a readable preparation directory")
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.extension().is_some_and(|kind| kind == extension))
        .map(|path| path.with_extension(""))
        .collect();
    stems.sort();
    stems
}

/// Open the library at `stem` and return it with its manifest. The file name
/// is the manifest's digest, and the manifest file ends with the library's.
pub(crate) fn open(stem: &Path, extension: &str) -> Option<(String, Library)> {
    let mut text = std::fs::read_to_string(stem.with_extension(extension)).ok()?;
    let split = text.strip_suffix('\n')?.rfind('\n')? + 1;
    let bound = text.split_off(split);
    let library = stem.with_extension("so");
    if stem.file_name()?.to_str()? != format!("{:016x}", digest(text.as_bytes()))
        || bound != format!("{:016x}\n", digest(&std::fs::read(&library).ok()?))
    {
        return None;
    }
    let path = CString::new(library.to_str()?).ok()?;
    // SAFETY: the library is one this runtime compiled from its own source.
    // It stays loaded for the life of the process.
    let library = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
    (!library.is_null()).then_some((text, Library(library)))
}

/// Compile `source`, in a file with extension `language`, and store it with
/// its manifest. Returns the stem to open.
pub(crate) fn compile(
    directory: &Path,
    manifest: &str,
    extension: &str,
    source: &str,
    language: &str,
    flags: &[&str],
) -> Option<PathBuf> {
    let stem = directory.join(format!("{:016x}", digest(manifest.as_bytes())));
    let code = stem.with_extension(language);
    // Files appear whole under their final names, whatever stops this run.
    let unfinished = stem.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&code, source).ok()?;
    let status = Command::new("clang")
        .args(flags)
        .arg("-o")
        .arg(&unfinished)
        .arg(&code)
        .arg("-lm")
        .status()
        .ok()?;
    if !status.success() {
        return None;
    }
    if std::env::var_os("PINCH64_HYBRID_KEEP_C").is_none() {
        let _ = std::fs::remove_file(&code);
    }
    let bound = digest(&std::fs::read(&unfinished).ok()?);
    std::fs::rename(&unfinished, stem.with_extension("so")).ok()?;
    std::fs::write(&unfinished, format!("{manifest}{bound:016x}\n")).ok()?;
    std::fs::rename(&unfinished, stem.with_extension(extension)).ok()?;
    Some(stem)
}
