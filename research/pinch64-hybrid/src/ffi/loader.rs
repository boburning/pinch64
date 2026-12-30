// SPDX-License-Identifier: GPL-3.0-or-later

//! Load a complete private build. The host toolchain, temporary root and
//! process environment are trusted. Plans can only supply guest words.

use super::Ctx;
use crate::compile::{self, Verified};
use crate::native::Function;
use libloading::os::unix::{Library, RTLD_LAZY, RTLD_LOCAL, RTLD_NOW};
use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, memfd_create};
use rustix::io::fcntl_dupfd_cloexec;
use std::fs::File;
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::sync::Arc;

mod dispatch;
pub(crate) use dispatch::Index;

#[cfg(test)]
mod tests;

type Entry = unsafe extern "C" fn(*mut Ctx) -> i32;

struct Module {
    entries: Vec<(Function, Entry)>,
    // Drop the handle after its symbols. Keep this fd number reserved
    // for the lifetime of the module.
    _library: Library,
    _image: File,
}

/// CPU functions compiled for this process. No entry point can outlive
/// its module. Preparing a plan does not install anything in a machine.
pub struct Prepared {
    modules: Vec<Arc<Module>>,
}

impl Prepared {
    /// Use the local Clang installation on Linux x86-64-v2. There is no
    /// import of previous builds. On failure the interpreter stays available.
    pub fn compile(plan: &str) -> io::Result<Self> {
        Self::load(compile::verified(plan)?)
    }

    pub(crate) fn load(batches: Vec<Verified>) -> io::Result<Self> {
        let modules = batches
            .into_iter()
            .map(|batch| Module::load(batch).map(Arc::new))
            .collect::<io::Result<_>>()?;
        Ok(Self { modules })
    }

    /// This code with `earlier` behind it. Where both have a matching part at
    /// an address, this one runs. Neither changes, so `earlier` can be in use.
    #[must_use]
    pub fn before(&self, earlier: &Self) -> Self {
        let modules = self.modules.iter().chain(&earlier.modules);
        Self {
            modules: modules.cloned().collect(),
        }
    }

    /// Number of distinct function parts resolved across all libraries.
    pub fn parts(&self) -> usize {
        self.modules.iter().map(|m| m.entries.len()).sum()
    }
}

// All additions to baseline x86-64 required by -march=x86-64-v2, including
// LAHF/SAHF in long mode (extended CPUID leaf 1, ECX bit 0).
pub(crate) fn supported() -> bool {
    use std::arch::x86_64::__cpuid;
    is_x86_feature_detected!("sse3")
        && is_x86_feature_detected!("ssse3")
        && is_x86_feature_detected!("sse4.1")
        && is_x86_feature_detected!("sse4.2")
        && is_x86_feature_detected!("popcnt")
        && is_x86_feature_detected!("cmpxchg16b")
        && __cpuid(0x8000_0000).eax >= 0x8000_0001
        && __cpuid(0x8000_0001).ecx & 1 != 0
}

impl Module {
    fn load(batch: Verified) -> io::Result<Self> {
        let (binding, functions, bytes) = batch.into_parts();
        let mut image = File::from(memfd_create(
            c"pinch64-functions",
            MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
        )?);
        image.write_all(&bytes)?;
        fcntl_add_seals(
            &image,
            SealFlags::GROW | SealFlags::SHRINK | SealFlags::WRITE | SealFlags::SEAL,
        )?;
        // dlclose need not unload an image. A later dlopen can match its
        // old name before inspecting the new file. Skip any resident names,
        // moving only upward through the available descriptor numbers.
        let path = loop {
            let fd = image.as_raw_fd();
            let path = format!("/proc/self/fd/{fd}");
            // SAFETY: RTLD_NOLOAD only looks for an existing handle.
            let resident =
                unsafe { Library::open(Some(&path), libc::RTLD_NOLOAD | RTLD_LOCAL | RTLD_LAZY) };
            if resident.is_err() {
                break path;
            }
            image = File::from(fcntl_dupfd_cloexec(&image, fd + 1)?);
        };
        // SAFETY: Verified only contains this process's own trusted compiler
        // output. The sealed image holds those very bytes. No caller can
        // provide native code, a file name, or a manifest to the loader.
        let library = unsafe { Library::open(Some(path), RTLD_LOCAL | RTLD_NOW) }
            .map_err(io::Error::other)?;
        // SAFETY: This byte is exported by exactly one compiler invocation.
        // Check the handle itself before accepting any F<n> from it, even
        // if the residency probe failed for some other reason.
        unsafe { library.get::<*const u8>(binding.as_bytes()) }
            .map_err(|_| io::Error::other("native library identity mismatch"))?;
        let mut entries = Vec::new();
        for (index, function) in functions.into_iter().enumerate() {
            let name = format!("F{index}");
            // SAFETY: write_c defines int F<n>(Ctx *) in this order. Resolve
            // on this handle only, retaining it for all uses of the pointers.
            let entry =
                unsafe { library.get::<Entry>(name.as_bytes()) }.map_err(io::Error::other)?;
            entries.push((function, *entry));
        }
        Ok(Self {
            entries,
            _library: library,
            _image: image,
        })
    }
}
