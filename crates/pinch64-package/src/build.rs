// SPDX-License-Identifier: GPL-3.0-or-later
//! One committed-source export and rebuild protocol. The producer decides
//! the target graph and flags. Cargo owns resolution, caching and compilation.

use crate::{
    core,
    inputs::{cargo_metadata, field, sha256},
    output,
    platform::Platform,
    source::{self, Revision},
    stage,
};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    ffi::{OsStr, OsString},
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    sync::LazyLock,
};

#[derive(clap::Args)]
pub struct BuildArgs {
    /// Committed Pinch64 revision.
    #[arg(long, default_value = "HEAD")]
    revision: String,
    /// Destination for the completed package and optional source.
    #[arg(long)]
    out: PathBuf,
    /// Write the corresponding source, including every locked registry crate.
    #[arg(long)]
    source: bool,
    /// Compare two builds. With --source, rebuild offline with an empty Cargo home.
    #[arg(long)]
    verify: bool,
    /// Train the profile with public cartridges and a 3D scene.
    #[arg(long)]
    pub(crate) pgo: bool,
}

pub(crate) struct Build<'a> {
    pub revision: &'a Revision,
    pub platform: Platform,
    pub work: PathBuf,
    pub source: PathBuf,
    pub target: PathBuf,
    pub home: PathBuf,
    pub offline: bool,
    pub vars: BTreeMap<OsString, OsString>,
}

fn keep(key: &str, clean_native: bool) -> bool {
    static OVERRIDE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"(?i)^(?:RUSTC|RUSTFLAGS|CARGO_ENCODED_RUSTFLAGS|RUSTDOCFLAGS|CARGO_INCREMENTAL",
        r"|RUSTUP_TOOLCHAIN|RUSTC_WRAPPER|RUSTC_WORKSPACE_WRAPPER|RUSTC_BOOTSTRAP",
        r"|CRATE_CC_NO_DEFAULTS|CARGO_UNSTABLE_\w+|CARGO_PROFILE_\w+|CARGO_BUILD_\w+|CARGO_TARGET_[\w.-]+",
        r"|(?:HOST_|TARGET_)?(?:CFLAGS|CXXFLAGS|CPPFLAGS|LDFLAGS)(?:_[\w.-]+)?",
        r"|GH_TOKEN|GITHUB_TOKEN)$"
    )).unwrap()
    });
    static NATIVE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)^(?:SLINT_.*|SDL3?_.*|CL|_CL_|LINK|_LINK_|CMAKE(?:_.*)?",
            r"|(?:HOST_|TARGET_)?(?:CC|CXX|AR)(?:_[\w.-]+)?)$"
        ))
        .unwrap()
    });
    // Resource limits are independent of the code generation recipe.
    if key.eq_ignore_ascii_case("CARGO_BUILD_JOBS")
        || key.eq_ignore_ascii_case("CMAKE_BUILD_PARALLEL_LEVEL")
    {
        return true;
    }
    !(OVERRIDE.is_match(key) || clean_native && NATIVE.is_match(key))
}

impl<'a> Build<'a> {
    pub(crate) fn new(
        revision: &'a Revision,
        work: &Path,
        offline: bool,
        clean_native: bool,
    ) -> Result<Self> {
        let platform = Platform::host()?;
        let source = work.join("src");
        let home = if offline {
            let path = work.join("cargo-home");
            fs::create_dir(&path)?;
            path
        } else {
            dunce::canonicalize(
                env::var_os("CARGO_HOME")
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from)
                    .or_else(|| env::home_dir().map(|h| h.join(".cargo")))
                    .context("unknown Cargo home")?,
            )?
        };
        let vars = env::vars_os()
            .filter(|(k, _)| {
                keep(
                    &k.to_string_lossy(),
                    clean_native || platform == Platform::Windows,
                )
            })
            .collect();
        let target = work.join("target");
        let mut build = Self {
            revision,
            platform,
            work: work.to_owned(),
            source,
            target,
            home,
            offline,
            vars,
        };
        build.set("CARGO_HOME", build.home.clone());
        build.set("CARGO_TARGET_DIR", build.target.clone());
        build.set("CARGO_BUILD_BUILD_DIR", build.target.clone());
        build.set("SOURCE_DATE_EPOCH", revision.epoch.to_string());
        build.set("LC_ALL", "C");
        if offline {
            build.set("CARGO_NET_OFFLINE", "true");
        }
        if clean_native && platform == Platform::Windows {
            build.set("CMAKE_GENERATOR", "Ninja");
        }
        let host = output(build.command("rustc").args(["--print", "host-tuple"]))?;
        ensure!(
            host.trim() == platform.target(),
            "expected a native {} toolchain",
            platform.target()
        );
        Ok(build)
    }

    pub(crate) fn set(&mut self, key: &str, value: impl Into<OsString>) {
        self.vars.insert(key.into(), value.into());
    }

    pub(crate) fn get<'b>(&'b self, key: &str, default: &'b str) -> &'b str {
        self.vars
            .get(OsStr::new(key))
            .and_then(|v| v.to_str())
            .unwrap_or(default)
    }

    pub(crate) fn command(&self, program: impl AsRef<OsStr>) -> Command {
        let mut cmd = Command::new(program);
        cmd.current_dir(&self.source).env_clear().envs(&self.vars);
        cmd
    }

    pub(crate) fn version(&self, program: &str) -> Result<String> {
        let value = output(self.command(program).arg("--version"))?;
        Ok(value
            .lines()
            .next()
            .context("missing tool version")?
            .trim()
            .to_owned())
    }

    pub(crate) fn metadata(&self, args: &[&str]) -> Result<Vec<Value>> {
        let packages = cargo_metadata(&self.source, &mut self.command("cargo"), args)?;
        if self.offline {
            let vendor = self.source.join("vendor").canonicalize()?;
            for pkg in &packages {
                if !pkg["source"].is_null() {
                    let manifest = Path::new(field(pkg, "manifest_path")?).canonicalize()?;
                    ensure!(
                        manifest.parent().and_then(Path::parent) == Some(&vendor),
                        "{} must come from the archived vendor directory",
                        field(pkg, "name")?
                    );
                }
            }
        }
        Ok(packages)
    }
}

pub(crate) fn registry_dir(packages: &[Value]) -> Result<String> {
    let mut registries = BTreeSet::new();
    for pkg in packages {
        if pkg["source"]
            .as_str()
            .is_some_and(|s| s.starts_with("registry+"))
        {
            let name = Path::new(field(pkg, "manifest_path")?)
                .parent()
                .and_then(Path::parent)
                .and_then(Path::file_name)
                .and_then(OsStr::to_str)
                .context("invalid registry path")?;
            registries.insert(name.to_owned());
        }
    }
    ensure!(
        registries.len() == 1,
        "expected a single registry, found {registries:?}"
    );
    Ok(registries.pop_first().unwrap())
}

pub(crate) fn repo() -> Result<PathBuf> {
    let top = output(Command::new("git").args(["rev-parse", "--show-toplevel"]))?;
    Ok(dunce::canonicalize(top.trim())?)
}

pub(crate) fn new_work(prefix: &str) -> Result<(tempfile::TempDir, PathBuf)> {
    let tmp = tempfile::Builder::new().prefix(prefix).tempdir()?;
    let path = dunce::canonicalize(tmp.path())?;
    Ok((tmp, path))
}

pub(crate) struct Artifacts {
    pub files: Vec<PathBuf>,
    pub binary_sha: String,
    pub registry: String,
}

impl BuildArgs {
    pub fn libretro(self) -> Result<()> {
        self.produce(false, |build, registry, _| {
            core::build(build, registry, self.pgo)
        })
    }

    pub(crate) fn produce(
        &self,
        player: bool,
        make: impl Fn(&mut Build<'_>, Option<&str>, bool) -> Result<Artifacts>,
    ) -> Result<()> {
        crate::interrupt::listen()?;
        let revision = Revision::resolve(&repo()?, &self.revision)?;
        if player {
            ensure!(!self.out.try_exists()?, "use a new output directory");
        }
        fs::create_dir_all(&self.out)?;
        let out = dunce::canonicalize(&self.out)?;
        let staged = tempfile::tempdir_in(&out)?;
        let (tmp, work) = new_work("p64-")?;
        revision.export(&work.join("src"))?;
        let mut build = Build::new(&revision, &work, false, player)?;
        let mut first = make(&mut build, None, true)?;
        let mut outputs = Vec::new();
        for path in &mut first.files {
            let staged_path = staged
                .path()
                .join(path.file_name().context("missing package name")?);
            fs::copy(&path, &staged_path)?;
            *path = staged_path;
            outputs.push(path.clone());
        }
        let source = if self.source {
            let file = revision.write_archive(&mut build.command("cargo"), &work, staged.path())?;
            outputs.push(file.clone());
            Some(file)
        } else {
            None
        };
        // Free the first compiler and vendor trees before the second build.
        tmp.close()?;
        if self.verify {
            let (_other, work) = new_work("p64-verify-")?;
            let dest = work.join("src");
            let receipt = if let Some(file) = &source {
                Some(source::receipt(
                    file,
                    &revision.commit,
                    &revision.renderer,
                    Some(&dest),
                )?)
            } else {
                revision.export(&dest)?;
                None
            };
            let mut build = Build::new(&revision, &work, source.is_some(), player)?;
            let registry = source.as_ref().map(|_| first.registry.as_str());
            let second = make(&mut build, registry, false)?;
            ensure!(
                first.files.len() == second.files.len(),
                "rebuild produced different outputs"
            );
            for (a, b) in first.files.iter().zip(second.files.iter()) {
                stage::compare(a, b)?;
            }
            ensure!(
                first.binary_sha == second.binary_sha,
                "rebuilt binary changed"
            );
            if let Some(receipt) = receipt
                && player
            {
                let player = &first.files[0];
                let file = player.with_added_extension("source-sha256");
                fs::write(&file, format!("{} {receipt}\n", sha256(player)?))?;
                outputs.push(file);
                println!("Verified source files SHA-256 {receipt}");
            }
            let origin = if self.source {
                "offline from the source archive"
            } else {
                "in another directory"
            };
            println!("verified: a second build {origin} is byte-identical");
        }
        crate::interrupt::check()?;
        for path in &outputs {
            let dest = out.join(path.file_name().unwrap());
            ensure!(
                !dest.try_exists()?,
                "output already exists: {}",
                dest.display()
            );
        }
        for path in outputs {
            let dest = out.join(path.file_name().unwrap());
            // A hard link within OUT gives create-new semantics even with two producers.
            match fs::hard_link(&path, &dest) {
                Ok(()) => (),
                Err(err) if err.kind() == io::ErrorKind::Unsupported => {
                    io::copy(
                        &mut fs::File::open(&path)?,
                        &mut fs::File::create_new(&dest)?,
                    )?;
                }
                Err(err) => return Err(err.into()),
            }
            println!("{}  sha256 {}", dest.display(), sha256(&dest)?);
        }
        println!(
            "{} sha256 {}",
            if player { "player" } else { "core" },
            first.binary_sha
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keep_build_limits_but_never_inherit_flag_overrides() {
        for key in [
            "CARGO_PROFILE_RELEASE_OPT_LEVEL",
            "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS",
            "HOST_CXXFLAGS_x86_64-pc-windows-msvc",
            "CARGO_BUILD_TARGET_DIR",
            "RUSTFLAGS",
            "RUSTUP_TOOLCHAIN",
            "CARGO_ENCODED_RUSTFLAGS",
            "RUSTC_WRAPPER",
            "RUSTC_BOOTSTRAP",
            "GH_TOKEN",
        ] {
            assert!(!keep(key, false), "{key}");
        }
        for key in [
            "SLINT_STYLE",
            "SDL3_STATIC",
            "CL",
            "_LINK_",
            "CXX",
            "HOST_CC_X86",
            "CMAKE_TOOLCHAIN_FILE",
        ] {
            assert!(!keep(key, true), "{key}");
        }
        for key in [
            "CARGO_BUILD_JOBS",
            "CMAKE_BUILD_PARALLEL_LEVEL",
            "CARGO_HOME",
            "PATH",
            "RUSTUP_HOME",
        ] {
            assert!(keep(key, true), "{key}");
        }
    }

    #[test]
    fn vendor_remap_requires_one_unambiguous_registry() -> Result<()> {
        let entry = |registry: &str| json!({"source":"registry+index","manifest_path":format!("/registry/src/{registry}/foo-1/Cargo.toml")});
        assert_eq!(registry_dir(&[entry("index"), entry("index")])?, "index");
        assert!(registry_dir(&[entry("index"), entry("other")]).is_err());
        assert!(registry_dir(&[]).is_err());
        Ok(())
    }
}
