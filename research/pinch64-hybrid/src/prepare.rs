// SPDX-License-Identifier: GPL-3.0-or-later

//! Compile discovered regions on a worker thread and keep them on disk.

use crate::cache::{self, digest};
use crate::region::Region;
use crate::{Counters, Options, RegionFn};
use std::collections::HashSet;
use std::ffi::{CString, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;

const SEMANTICS: &str = include_str!("../csrc/sem.h");
const FLAGS: [&str; 8] = [
    "-O1",
    "-march=x86-64-v2",
    "-ffp-contract=off",
    "-fno-math-errno",
    "-fno-strict-aliasing",
    "-fPIC",
    "-shared",
    "-w",
];
/// Words of code per compiler run.
const BATCH_WORDS: usize = 6000;

pub(crate) struct Installed {
    pub(crate) region: Region,
    pub(crate) run: RegionFn,
}

// SAFETY: a region function has no state of its own.
unsafe impl Send for Installed {}

struct Batch {
    installed: Vec<Installed>,
    failed: bool,
    cpu_ns: u64,
}

pub(crate) struct Preparer {
    requests: Option<Sender<Vec<Region>>>,
    results: Receiver<Batch>,
    worker: Option<JoinHandle<()>>,
    known: HashSet<u64>,
    waiting: Vec<Region>,
    ready: Vec<Installed>,
    compiling: Vec<Region>,
    in_flight: usize,
    /// Removed at the end when no cache directory was given.
    temporary: Option<PathBuf>,
    root: PathBuf,
    fixed: bool,
    withhold: Option<u64>,
    withheld: u64,
    from_cache: u64,
    discovered: u64,
    batches: u64,
    failures: u64,
    cpu_ns: u64,
}

pub(crate) fn children_cpu_ns() -> u64 {
    // SAFETY: `getrusage` fills the zeroed struct it is given.
    let usage = unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_CHILDREN, &raw mut usage);
        usage
    };
    let ns = |time: libc::timeval| time.tv_sec as u64 * 1_000_000_000 + time.tv_usec as u64 * 1000;
    ns(usage.ru_utime) + ns(usage.ru_stime)
}

/// Load the batch at `stem`, whose manifest lists its regions in order.
fn load(stem: &Path) -> Option<Vec<Installed>> {
    let (manifest, library) = cache::open(stem, "regions")?;
    manifest
        .lines()
        .enumerate()
        .map(|(index, line)| {
            let name = CString::new(format!("R{index}")).expect("no NUL");
            let run = library.symbol(&name)?;
            Some(Installed {
                region: Region::from_line(line)?,
                // SAFETY: `write_c` gives each `R` symbol this signature.
                run: unsafe { std::mem::transmute::<*mut c_void, RegionFn>(run) },
            })
        })
        .collect()
}

fn compile(directory: &Path, regions: &[Region]) -> Option<Vec<Installed>> {
    let mut source = String::from("#include \"sem.h\"\n");
    let mut manifest = String::new();
    for (index, region) in regions.iter().enumerate() {
        region.write_c(&format!("R{index}"), &mut source);
        manifest.push_str(&region.to_line());
        manifest.push('\n');
    }
    load(&cache::compile(
        directory, &manifest, "regions", &source, "c", &FLAGS,
    )?)
}

impl Preparer {
    pub(crate) fn new(options: &Options) -> Self {
        let version = digest(
            format!(
                "{SEMANTICS}{}{}",
                include_str!("region.rs"),
                FLAGS.join(" ")
            )
            .as_bytes(),
        );
        let root = options.cache.clone().unwrap_or_else(|| {
            static ENGINES: AtomicU32 = AtomicU32::new(0);
            let engine = ENGINES.fetch_add(1, Ordering::Relaxed);
            std::env::temp_dir().join(format!("hybrid-{}-{engine}", std::process::id()))
        });
        let temporary = options.cache.is_none().then(|| root.clone());
        let directory = root.join(format!("{version:016x}"));
        std::fs::create_dir_all(&directory).expect("a writable preparation directory");
        std::fs::write(directory.join("sem.h"), SEMANTICS).expect("write sem.h");
        let stems = cache::stems(&directory, "regions");
        let (requests, incoming) = channel::<Vec<Region>>();
        let (outgoing, results) = channel();
        let worker = std::thread::Builder::new()
            .name("hybrid-prepare".into())
            .spawn(move || {
                for regions in incoming {
                    let before = children_cpu_ns();
                    let installed = compile(&directory, &regions);
                    let batch = Batch {
                        failed: installed.is_none(),
                        installed: installed.unwrap_or_default(),
                        cpu_ns: children_cpu_ns() - before,
                    };
                    if outgoing.send(batch).is_err() {
                        return;
                    }
                }
            })
            .expect("start the preparation thread");
        let mut preparer = Self {
            requests: Some(requests),
            results,
            worker: Some(worker),
            known: HashSet::new(),
            waiting: Vec::new(),
            ready: Vec::new(),
            compiling: Vec::new(),
            in_flight: 0,
            temporary,
            root,
            fixed: options.fixed,
            withhold: options.withhold,
            withheld: 0,
            from_cache: 0,
            discovered: 0,
            batches: 0,
            failures: 0,
            cpu_ns: 0,
        };
        for installed in stems.iter().filter_map(|stem| load(stem)).flatten() {
            if preparer.admit(&installed.region) {
                preparer.from_cache += 1;
                preparer.ready.push(installed);
            }
        }
        preparer
    }

    /// Where prepared code of either processor is kept.
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    fn admit(&mut self, region: &Region) -> bool {
        let digest = digest(region.to_line().as_bytes());
        if !self.known.insert(digest) {
            return false;
        }
        if self
            .withhold
            .is_some_and(|one_in| digest.is_multiple_of(one_in))
        {
            self.withheld += 1;
            return false;
        }
        true
    }

    pub(crate) fn request(&mut self, region: Region) {
        if self.fixed {
            return;
        }
        // An inner loop is often noticed before the code around it. Keep the
        // larger region when one covers the other.
        if self
            .waiting
            .iter()
            .chain(&self.compiling)
            .any(|other| other.covers(&region))
        {
            return;
        }
        if self.admit(&region) {
            self.discovered += 1;
            self.waiting.retain(|other| !region.covers(other));
            self.waiting.push(region);
        }
    }

    /// Hand waiting regions to the worker, one batch at a time.
    pub(crate) fn submit(&mut self) {
        if self.in_flight == 0 && !self.waiting.is_empty() {
            let mut words = 0;
            let count = self
                .waiting
                .iter()
                .take_while(|region| {
                    words += region.words();
                    words <= BATCH_WORDS
                })
                .count()
                .max(1);
            let rest = self.waiting.split_off(count);
            let batch = std::mem::replace(&mut self.waiting, rest);
            self.compiling.clone_from(&batch);
            self.in_flight += 1;
            self.batches += 1;
            self.requests
                .as_ref()
                .expect("open until drop")
                .send(batch)
                .expect("the worker is running");
        }
    }

    fn receive(&mut self, batch: Batch) {
        self.in_flight -= 1;
        self.compiling.clear();
        self.failures += u64::from(batch.failed);
        self.cpu_ns += batch.cpu_ns;
        self.ready.extend(batch.installed);
    }

    pub(crate) fn finished(&mut self) -> Vec<Installed> {
        while let Ok(batch) = self.results.try_recv() {
            self.receive(batch);
        }
        std::mem::take(&mut self.ready)
    }

    pub(crate) fn finish(&mut self) {
        loop {
            self.submit();
            if self.in_flight == 0 {
                return;
            }
            let batch = self.results.recv().expect("the worker is running");
            self.receive(batch);
        }
    }

    pub(crate) fn count(&self, counters: &mut Counters) {
        counters.regions_from_cache = self.from_cache;
        counters.regions_withheld = self.withheld;
        counters.regions_discovered = self.discovered;
        counters.compile_batches = self.batches;
        counters.compile_failures = self.failures;
        counters.compile_cpu_ns = self.cpu_ns;
    }
}

impl Drop for Preparer {
    fn drop(&mut self) {
        self.requests = None;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        if let Some(directory) = &self.temporary {
            let _ = std::fs::remove_dir_all(directory);
        }
    }
}
