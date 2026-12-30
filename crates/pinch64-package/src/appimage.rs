// SPDX-License-Identifier: GPL-3.0-or-later
//! AppImage type 2 runtime. One set of source pins drives fetching, notices,
//! pack receipts, corresponding source and the reconstruction checker.

use crate::inputs::sha256;
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[cfg(target_os = "linux")]
mod image;
mod notices;
mod runtime;
mod sources;
#[cfg(target_os = "linux")]
pub(crate) use image::inspect;

const RECORDS: [&str; 3] = ["runtime.json", "packages.txt", "link-inputs.txt"];
const RUNTIME_REPOSITORY: &str = "https://github.com/AppImage/type2-runtime";
const RUNTIME_COMMIT: &str = "fedfad51acc2860b2916a1eef32ba4a500ff31ef";
const RUNTIME_SOURCE: &str = "type2-runtime-fedfad51acc2.tar.gz";
const ALPINE: &str = "alpine-minirootfs-3.21.10-x86_64.tar.gz";
const ALPINE_URL: &str = "https://dl-cdn.alpinelinux.org/alpine/v3.21/releases/x86_64/alpine-minirootfs-3.21.10-x86_64.tar.gz";
const ALPINE_SHA: &str = "d225c786541b5ae5ba006ef541701d9ecc7e732bd16317c08adfb93212345efa";
const MUSL_DEV: &str = "musl-dev-1.2.5-r12";
const MUSL_PACKAGING: &str = "alpine-musl-1.2.5-r12.tar.gz";
const APORTS_REPOSITORY: &str = "https://github.com/alpinelinux/aports";
const APORTS_COMMIT: &str = "5245849e14d213abe18d589b4b80d65793327940";

struct Library {
    name: &'static str,
    file: &'static str,
    url: &'static str,
    digest: &'static str,
    version: &'static str,
    license: &'static str,
    text: &'static str,
}

const SOURCES: [Library; 4] = [
    Library {
        name: "libfuse",
        file: "fuse-3.15.0.tar.xz",
        url: "https://github.com/libfuse/libfuse/releases/download/fuse-3.15.0/fuse-3.15.0.tar.xz",
        digest: "70589cfd5e1cff7ccd6ac91c86c01be340b227285c5e200baa284e401eea2ca0",
        version: "3.15.0",
        license: "LGPL-2.1-only",
        text: "LGPL2.txt",
    },
    Library {
        name: "squashfuse",
        file: "squashfuse-0.5.2.tar.gz",
        url: "https://github.com/vasi/squashfuse/releases/download/0.5.2/squashfuse-0.5.2.tar.gz",
        digest: "54e4baaa20796e86a214a1f62bab07c7c361fb7a598375576d585712691178f5",
        version: "0.5.2",
        license: "BSD-2-Clause",
        text: "LICENSE",
    },
    Library {
        name: "zstd",
        file: "zstd-1.5.7.tar.gz",
        url: "https://github.com/facebook/zstd/releases/download/v1.5.7/zstd-1.5.7.tar.gz",
        digest: "eb33e51f49a15e023950cd7825ca74a4a2b43db8354825ac24fc1b7ee09e6fa3",
        version: "1.5.7",
        license: "BSD-3-Clause",
        text: "LICENSE",
    },
    Library {
        name: "musl",
        file: "musl-1.2.5.tar.gz",
        url: "https://distfiles.alpinelinux.org/distfiles/v3.21/musl-1.2.5.tar.gz https://musl.libc.org/releases/musl-1.2.5.tar.gz",
        digest: "a9a118bbe84d8764da0ea0d28b3ab3fae8477fc7e4085d90102b8596fc7c75e4",
        version: "1.2.5",
        license: "MIT",
        text: "COPYRIGHT",
    },
];

pub(crate) const PUBLISHED: [&str; 6] = [
    RUNTIME_SOURCE,
    SOURCES[0].file,
    SOURCES[1].file,
    SOURCES[2].file,
    SOURCES[3].file,
    MUSL_PACKAGING,
];

pub(crate) use sources::{bundle, pack_receipt};

#[derive(clap::Subcommand)]
pub enum AppImage {
    /// List the six runtime source archives required by release assembly.
    Published,
    /// Validate the extracted runtime sources and obtain the pinned build root if needed.
    PrepareSources { dir: PathBuf },
    /// Download and verify all pinned inputs into a new directory.
    Fetch { dir: PathBuf },
    /// Build and compare two runtimes in a disposable Alpine container.
    Runtime { sources: PathBuf, out: PathBuf },
    /// Pack one verified Linux player archive or a directory containing one.
    Pack(Pack),
    /// Gather the exact Linux release inputs and receipts into a fresh directory.
    Collect {
        players: PathBuf,
        sources: PathBuf,
        out: PathBuf,
    },
}

impl AppImage {
    pub fn run(self) -> Result<()> {
        crate::interrupt::listen()?;
        match self {
            Self::Published => println!("{}", PUBLISHED.join("\n")),
            Self::PrepareSources { dir } => sources::prepare(&dir)?,
            Self::Fetch { dir } => sources::fetch(&dir)?,
            Self::Runtime { sources, out } => runtime::build(&sources, &out)?,
            Self::Pack(pack) => pack.run()?,
            Self::Collect {
                players,
                sources,
                out,
            } => collect(&players, &sources, &out)?,
        }
        crate::interrupt::check()
    }
}

fn regular(path: &Path) -> Result<()> {
    ensure!(
        fs::symlink_metadata(path)
            .with_context(|| format!("missing {}", path.display()))?
            .is_file(),
        "expected a regular file: {}",
        path.display()
    );
    Ok(())
}

fn check_sources(dir: &Path) -> Result<()> {
    for name in PUBLISHED
        .into_iter()
        .chain(["type2-runtime.commit", "aports.commit"])
    {
        regular(&dir.join(name))?;
    }
    for source in &SOURCES {
        ensure!(
            sha256(&dir.join(source.file))? == source.digest,
            "unexpected SHA-256 for {}",
            source.file
        );
    }
    ensure!(
        fs::read_to_string(dir.join("type2-runtime.commit"))?.trim() == RUNTIME_COMMIT,
        "sources are for another runtime commit"
    );
    ensure!(
        fs::read_to_string(dir.join("aports.commit"))?.trim() == APORTS_COMMIT,
        "sources are for another aports commit"
    );
    Ok(())
}

#[derive(clap::Args)]
pub struct Pack {
    player: PathBuf,
    runtime: PathBuf,
    sources: PathBuf,
    /// Defaults to the player basename with an AppImage extension.
    out: Option<PathBuf>,
    /// Compare two images from separate directories and record the inputs.
    #[arg(long)]
    verify: bool,
}

fn image_path(player: &Path) -> Result<PathBuf> {
    let stem = player
        .file_name()
        .and_then(|s| s.to_str())
        .and_then(|name| name.strip_suffix(".tar.gz"))
        .context("expected a Linux player tar.gz")?;
    Ok(player.with_file_name(format!("{stem}.AppImage")))
}

impl Pack {
    fn run(mut self) -> Result<()> {
        ensure!(
            cfg!(target_os = "linux"),
            "pack AppImages on Linux with squashfs-tools"
        );
        if self.player.is_dir() {
            self.player = crate::verify::single(&self.player, "pinch64-player-", ".tar.gz")?;
        }
        let out = self.out.take().unwrap_or(image_path(&self.player)?);
        ensure!(
            !out.try_exists()? && !out.with_added_extension("inputs.json").try_exists()?,
            "use a new AppImage output path"
        );
        check_sources(&self.sources)?;
        let expected = runtime::record(&self.runtime, &self.sources)?;
        let stored: serde_json::Value =
            serde_json::from_slice(&fs::read(self.runtime.join("runtime.json"))?)?;
        ensure!(
            stored == expected,
            "runtime or sources differ from the build record"
        );
        let work = tempfile::tempdir_in(out.parent().context("missing output directory")?)?;
        let licenses = notices::files(&self.runtime, &self.sources, &stored)?;
        #[cfg(target_os = "linux")]
        {
            let input_hash = sha256(&self.player)?;
            let build = |name: &str| {
                image::pack(
                    &self.player,
                    &self.runtime,
                    &licenses,
                    &work.path().join(name),
                )
            };
            let first = build("a")?;
            let hash = sha256(&first)?;
            if self.verify {
                ensure!(
                    hash == sha256(&build("other-path")?)?,
                    "two AppImage packs differ"
                );
            }
            ensure!(
                input_hash == sha256(&self.player)?
                    && runtime::record(&self.runtime, &self.sources)? == stored,
                "player, runtime or sources changed during packing"
            );
            fs::hard_link(&first, &out)?;
            if self.verify {
                let receipt = pack_receipt(&self.player, &out, &self.sources)?;
                fs::write(out.with_added_extension("inputs.json"), receipt)?;
                println!("Verified a second byte-identical AppImage");
            }
            println!("{hash}  {}", out.display());
        }
        #[cfg(not(target_os = "linux"))]
        let _ = (work, licenses);
        Ok(())
    }
}

fn collect(players: &Path, sources: &Path, out: &Path) -> Result<()> {
    ensure!(!out.try_exists()?, "use a new collection directory");
    check_sources(sources)?;
    let player = crate::verify::single(players, "pinch64-player-", ".tar.gz")?;
    let image = crate::verify::single(players, "pinch64-player-", ".AppImage")?;
    ensure!(
        image == image_path(&player)?,
        "AppImage and player name mismatch"
    );
    let receipt = image.with_added_extension("inputs.json");
    let rebuilt = player.with_added_extension("source-sha256");
    ensure!(
        fs::read(&receipt)? == pack_receipt(&player, &image, sources)?,
        "AppImage receipt differs"
    );
    let copy = |file: &Path| -> Result<()> {
        regular(file)?;
        fs::copy(
            file,
            out.join(file.file_name().context("missing input name")?),
        )?;
        Ok(())
    };
    fs::create_dir(out)?;
    for file in [player, rebuilt, image, receipt] {
        copy(&file)?;
    }
    for name in PUBLISHED {
        copy(&sources.join(name))?;
    }
    Ok(())
}

fn jobs() -> usize {
    std::env::var("CARGO_BUILD_JOBS")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get()))
}
