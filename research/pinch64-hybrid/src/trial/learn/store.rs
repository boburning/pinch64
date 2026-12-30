// SPDX-License-Identifier: GPL-3.0-or-later

//! A private, disposable store of plain learned plans. Never trust a file
//! name as evidence of its contents, or persist a compiler's binary output.

use super::Learner;
use crate::trial::{compile, hex};
use pinch64_host::{SaveLock, write_owned_state};
use pinch64_hybrid_machine::{BusTiming, TimingProfile, snapshot_schema};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

// Bound both reading and publishing. Even a valid plan can grow as new
// scenes are visited. A full store leaves the previous plan intact.
const MAX_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Clone, Serialize)]
struct Key {
    cartridge: [u8; 32],
    engine: [u8; 32],
    core_version: &'static str,
    timing: TimingProfile,
    drawing_percent: u8,
    compiler: String,
    plan_version: u32,
    arch: &'static str,
}

impl Key {
    fn current(cartridge: [u8; 32], compiler: String) -> Self {
        Self {
            cartridge,
            engine: snapshot_schema(),
            core_version: pinch64_core::VERSION,
            timing: BusTiming.profile(),
            drawing_percent: BusTiming::DRAWING_PERCENT,
            compiler,
            plan_version: 1,
            arch: std::env::consts::ARCH,
        }
    }

    fn digest(&self) -> io::Result<[u8; 32]> {
        Ok(Sha256::digest(serde_json::to_vec(self)?).into())
    }
}

pub(super) struct Store {
    directory: PathBuf,
    key: [u8; 32],
}

impl Store {
    pub(super) fn open(root: &Path, cartridge: [u8; 32]) -> io::Result<Self> {
        let key = Key::current(cartridge, compile::version()?).digest()?;
        let directory = root.join(hex(key));
        fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&directory)?;
        let metadata = directory.symlink_metadata()?;
        if !metadata.is_dir() || metadata.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::other("expected a private plan directory"));
        }
        Ok(Self { directory, key })
    }

    // Lock the stable directory, not a file we replace. Hold it only for
    // local I/O and merging, never for compilation or guest execution.
    fn lock(&self) -> io::Result<SaveLock> {
        let start = Instant::now();
        loop {
            match SaveLock::acquire(File::open(&self.directory)?) {
                Err(e)
                    if e.kind() == io::ErrorKind::WouldBlock
                        && start.elapsed() < Duration::from_secs(5) =>
                {
                    std::thread::sleep(Duration::from_millis(5));
                }
                result => return result,
            }
        }
    }

    fn checksum(&self, plan: &[u8]) -> [u8; 32] {
        Sha256::new_with_prefix(self.key)
            .chain_update(plan)
            .finalize()
            .into()
    }

    pub(super) fn load(&self) -> io::Result<Option<(String, Learner)>> {
        self.read(&self.lock()?)
    }

    fn read(&self, _lock: &SaveLock) -> io::Result<Option<(String, Learner)>> {
        let read = |name: &str, limit: u64| -> io::Result<Vec<u8>> {
            let path = self.directory.join(name);
            match path.symlink_metadata() {
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
                Ok(m) if m.is_file() && m.len() <= limit => (),
                Ok(_) => return Ok(Vec::new()),
                Err(e) => return Err(e),
            }
            let mut bytes = Vec::new();
            File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
            Ok(bytes)
        };
        let plan = read("learned.plan", MAX_BYTES)?;
        if plan.is_empty()
            || plan.len() as u64 > MAX_BYTES
            || read("sha256", 32)? != self.checksum(&plan)
        {
            return Ok(None);
        }
        // Compile exactly the bytes checked here, with no reopen by path.
        Ok(String::from_utf8(plan)
            .ok()
            .and_then(|text| Learner::from_plan(&text).map(|learner| (text, learner))))
    }

    pub(super) fn publish(&self, lessons: &[String]) -> io::Result<usize> {
        let lock = self.lock()?;
        let (old, mut history) = self.read(&lock)?.unwrap_or_default();
        let mut plan = history
            .additions(lessons)
            .ok_or_else(|| io::Error::other("invalid lesson"))?;
        let count = plan.lines().count() + old.lines().count();
        if !plan.is_empty() {
            plan.push_str(&old);
            if plan.len() as u64 > MAX_BYTES {
                return Err(io::Error::other("learned plan too large"));
            }
            // Each rename publishes complete bytes. An interruption between
            // them leaves a checksum mismatch, which is always a cold start.
            write_owned_state(&self.directory.join("learned.plan"), plan.as_bytes())
                .map_err(io::Error::other)?;
            write_owned_state(
                &self.directory.join("sha256"),
                &self.checksum(plan.as_bytes()),
            )
            .map_err(io::Error::other)?;
        }
        Ok(count)
    }
}

#[test]
fn every_validity_input_selects_a_different_entry() {
    let cart = pinch64_fixtures::image(&[0x2610_0001, 0x1000_fffe, 0]);
    let image = pinch64_hybrid_machine::CartridgeImage::from_bytes(cart).unwrap();
    let key = Key::current(image.sha256(), "compiler A".into());
    let original = key.digest().unwrap();
    let different = |change: fn(&mut Key)| {
        let mut other = key.clone();
        change(&mut other);
        assert_ne!(original, other.digest().unwrap());
    };
    different(|k| k.cartridge[0] ^= 1);
    different(|k| k.engine[0] ^= 1);
    different(|k| k.core_version = "other");
    different(|k| k.timing.name = "other");
    different(|k| k.timing.version += 1);
    different(|k| *k.timing.costs.get_mut("slice_ticks").unwrap() += 1);
    different(|k| k.drawing_percent -= 1);
    different(|k| k.compiler = "compiler B".into());
    different(|k| k.plan_version += 1);
    different(|k| k.arch = "other");
}
