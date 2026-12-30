// SPDX-License-Identifier: GPL-3.0-or-later
//! Native player and standalone driver-kit paths, runtime dependencies and
//! redistributable selection. Cross-host fixtures exercise the policy.

use crate::{
    build::Build, inputs::sha256, notices::package, platform::Platform, release::version_numbers,
    stage::Stage,
};
use anyhow::{Context, Result, ensure};
use memchr::memmem;
use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    env, fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};

pub(crate) const REQUIRED: [&str; 3] = ["vcruntime140.dll", "vcruntime140_1.dll", "msvcp140.dll"];

pub(crate) fn crt_dll(name: &str) -> bool {
    static CRT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)^(?:msvcp140(?:_1|_2|_atomic_wait|_codecvt_ids)?|vcruntime140(?:_1)?|concrt140)\.dll$"
    ).unwrap()
    });
    CRT.is_match(name)
}

fn crt(tools: &str, redist: &Path) -> Result<(String, PathBuf)> {
    let [major, minor, _] =
        version_numbers(tools.trim_end_matches('\\')).context("use an x64 MSVC developer shell")?;
    ensure!(major == 14, "unknown MSVC tools {tools}");
    let family = match minor {
        30..=49 => 143,
        50..=59 => 145,
        _ => anyhow::bail!("unknown Visual C++ runtime family for {tools}"),
    };
    let folder = format!("x64/Microsoft.VC{family}.CRT");
    let mut found = Vec::new();
    for entry in fs::read_dir(redist.parent().context("missing VCToolsRedistDir")?)? {
        let path = entry?.path();
        let Some(name) = path.file_name().and_then(|v| v.to_str()) else {
            continue;
        };
        if let Some(version) = version_numbers(name)
            && version[0] == 14
            && version[1] >= minor
            && path.join(&folder).join("vcruntime140.dll").is_file()
        {
            found.push((version, name.to_owned(), path.join(&folder)));
        }
    }
    let (_, version, path) = found
        .into_iter()
        .max()
        .with_context(|| format!("no VC++ runtime 14.{minor} or newer with {folder}"))?;
    Ok((version, path))
}

pub(crate) fn install(stage: &Stage, info: &mut Value) -> Result<Vec<Value>> {
    let tools = env::var("VCToolsVersion").context("use an x64 MSVC developer shell")?;
    let redist = env::var_os("VCToolsRedistDir").context("missing VCToolsRedistDir")?;
    let (version, dir) = crt(&tools, Path::new(&redist))?;
    let sdk = env::var("WindowsSDKVersion").unwrap_or_else(|_| "unavailable".into());
    info["msvc_tools"] = json!(tools.trim_end_matches('\\'));
    info["msvc_redist"] = json!(version);
    info["windows_sdk"] = json!(sdk.trim_end_matches('\\'));
    let mut components = Vec::new();
    let mut files = Vec::new();
    for file in fs::read_dir(dir)? {
        let file = file?;
        let name = file.file_name().to_string_lossy().to_ascii_lowercase();
        if file.file_type()?.is_file() && crt_dll(&name) {
            files.push((name, file.path()));
        }
    }
    files.sort();
    for (name, path) in files {
        stage.copy(&path, &name)?;
        components.push(json!({"type":"library","bom-ref":format!("microsoft:{name}"),"name":name,"version":version,
            "supplier":{"name":"Microsoft"},"licenses":[{"license":{"name":"Microsoft redistribution terms of Visual Studio"}}],
            "hashes":[{"alg":"SHA-256","content":sha256(&stage.path.join(name))?}]}));
    }
    Ok(components)
}

#[cfg(windows)]
fn short(path: &Path) -> PathBuf {
    use std::{
        ffi::OsString,
        os::windows::ffi::{OsStrExt, OsStringExt},
        ptr,
    };
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: query the required buffer length with a terminated path, then
    // fill that many UTF-16 units. A volume may disable 8.3 aliases.
    unsafe {
        let size = GetShortPathNameW(wide.as_ptr(), ptr::null_mut(), 0);
        if size == 0 {
            return path.into();
        }
        let mut data = vec![0u16; size as usize];
        let count = GetShortPathNameW(wide.as_ptr(), data.as_mut_ptr(), size);
        if count == 0 || count >= size {
            return path.into();
        }
        OsString::from_wide(&data[..count as usize]).into()
    }
}

#[cfg(not(windows))]
fn short(path: &Path) -> PathBuf {
    path.into()
}

#[cfg(windows)]
fn ansi(text: &str) -> Result<Vec<u8>> {
    use std::ptr;
    use windows_sys::Win32::Globalization::{CP_ACP, WideCharToMultiByte};
    let units: Vec<u16> = text.encode_utf16().collect();
    let n = units.len().try_into()?;
    // SAFETY: input length is in code units. The output buffer is exactly
    // the byte count returned by the first call using the same code page.
    unsafe {
        let size = WideCharToMultiByte(
            CP_ACP,
            0,
            units.as_ptr(),
            n,
            ptr::null_mut(),
            0,
            ptr::null(),
            ptr::null_mut(),
        );
        ensure!(size > 0, "could not encode build path");
        let mut result = vec![0; size as usize];
        let wrote = WideCharToMultiByte(
            CP_ACP,
            0,
            units.as_ptr(),
            n,
            result.as_mut_ptr(),
            size,
            ptr::null(),
            ptr::null_mut(),
        );
        ensure!(wrote == size, "could not convert build path");
        Ok(result)
    }
}

fn cl_trim(path: &Path) -> String {
    let path = path.display().to_string();
    // Microsoft argument quoting doubles the trailing slash before a quote.
    if path.contains(char::is_whitespace) {
        format!("\"/d1trimfile:{path}\\\\\"")
    } else {
        format!("/d1trimfile:{path}\\")
    }
}

pub(crate) type Roots = Vec<(PathBuf, &'static str)>;

pub(crate) fn maps(
    build: &mut Build<'_>,
    packages: &[Value],
    registry_crate: &str,
    native: &[&str],
) -> Result<Roots> {
    let registry = package(packages, registry_crate)?
        .1
        .parent()
        .context("missing registry")?
        .to_owned();
    let roots = vec![
        (build.home.clone(), "/cargo"),
        (build.source.clone(), "/pinch64"),
        (build.target.clone(), "/target"),
        (registry, "/vendor"),
    ];
    let mut rust = Vec::new();
    let mut c = Vec::new();
    for (root, label) in &roots {
        let path = root.to_str().context("non-UTF-8 build path")?;
        rust.push(format!("--remap-path-prefix={path}={label}"));
        if build.platform == Platform::Linux {
            ensure!(
                !path.contains(char::is_whitespace),
                "use build and Cargo paths without spaces: {path}"
            );
            c.push(format!("-ffile-prefix-map={path}={label}"));
        }
    }
    if build.platform == Platform::Windows {
        rust.extend([
            "-Clink-arg=/Brepro".to_owned(),
            "-Clink-arg=/DEBUG:NONE".into(),
        ]);
        // Avoid overlapping MSVC trim roots. Native build scripts may name
        // dependencies by their short aliases, which differ across layouts.
        let mut paths = vec![
            build.source.join("crates"),
            build.source.join("third_party"),
            build.target.clone(),
        ];
        for name in native {
            let path = package(packages, name)?.1;
            for form in [path.to_owned(), short(path)] {
                if !paths.contains(&form) {
                    paths.push(form);
                }
            }
        }
        let flags = paths
            .iter()
            .map(|p| cl_trim(p))
            .collect::<Vec<_>>()
            .join(" ");
        ensure!(
            flags.encode_utf16().count() <= 1024,
            "use shorter Cargo and build paths for the MSVC CL limit"
        );
        build.set("CL", flags);
    } else {
        build.set("CFLAGS", c.join(" "));
        build.set("CXXFLAGS", c.join(" "));
    }
    build.set("CARGO_ENCODED_RUSTFLAGS", rust.join("\x1f"));
    Ok(roots)
}

pub(crate) fn check_paths(image: &[u8], platform: Platform, roots: &Roots) -> Result<()> {
    let normalized;
    let windows = platform == Platform::Windows;
    let image = if windows {
        normalized = image
            .iter()
            .map(|b| {
                if *b == b'\\' {
                    b'/'
                } else {
                    b.to_ascii_lowercase()
                }
            })
            .collect::<Vec<_>>();
        &normalized[..]
    } else {
        image
    };
    for (root, label) in roots {
        for path in BTreeSet::from([root.to_owned(), short(root)]) {
            let mut key = path
                .to_str()
                .context("non-UTF-8 build path")?
                .replace('\\', "/");
            if !key.ends_with('/') {
                key.push('/');
            }
            let mut needles = Vec::new();
            if windows {
                key.make_ascii_lowercase();
                needles.push(
                    key.encode_utf16()
                        .flat_map(u16::to_le_bytes)
                        .collect::<Vec<_>>(),
                );
                #[cfg(windows)]
                needles.push(ansi(&key)?);
            }
            needles.push(key.into_bytes());
            ensure!(
                !needles.iter().any(|n| memmem::find(image, n).is_some()),
                "binary contains a local source path for {label}"
            );
        }
    }
    Ok(())
}

pub(crate) fn imports(stage: &Stage, platform: Platform, floor: &Value) -> Result<()> {
    let needed = floor["needed"]
        .as_array()
        .context("missing runtime dependencies")?;
    ensure!(!needed.is_empty(), "missing runtime dependencies");
    for item in needed {
        let name = item
            .as_str()
            .context("invalid import")?
            .to_ascii_lowercase();
        ensure!(
            !["libqt", "qt5", "qt6", "libsdl3", "sdl3"]
                .iter()
                .any(|s| name.starts_with(s)),
            "unexpected dynamic dependency {name}"
        );
        if platform == Platform::Windows
            && ["vcruntime", "msvcp", "concrt"]
                .iter()
                .any(|s| name.starts_with(s))
        {
            ensure!(
                crt_dll(&name) && stage.path.join(&name).is_file(),
                "missing runtime DLL {name}"
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_selection_requires_toolset_floor_family_and_x64() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        for (version, folder) in [
            ("14.42.999", "x64/Microsoft.VC143.CRT"),
            ("14.44.120", "x64/Microsoft.VC143.CRT"),
            ("14.44.13", "x64/Microsoft.VC143.CRT"),
            ("14.53.11", "x64/Microsoft.VC145.CRT"),
            ("14.48.92", "x86/Microsoft.VC143.CRT"),
        ] {
            let path = tmp.path().join(version).join(folder);
            fs::create_dir_all(&path)?;
            fs::write(path.join("vcruntime140.dll"), "runtime")?;
        }
        let chosen = tmp.path().join("14.53.11");
        assert_eq!(crt("14.44.199\\", &chosen)?.0, "14.44.120");
        assert!(crt("14.45.100", &chosen).is_err());
        assert!(crt("14.66.123", &chosen).is_err());
        assert!(!crt_dll("msvcp140d.dll") && crt_dll("MSVCP140_Atomic_Wait.DLL"));
        Ok(())
    }

    #[test]
    fn reject_mixed_case_wide_and_narrow_msvc_paths() {
        let roots = vec![(PathBuf::from(r"C:\Build\tree"), "/pinch64")];
        for text in [r"C:\BUILD\TREE\source.rs", "c:/Build/tree/source.rs"] {
            assert!(check_paths(text.as_bytes(), Platform::Windows, &roots).is_err());
            let wide = text
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>();
            assert!(check_paths(&wide, Platform::Windows, &roots).is_err());
        }
        assert!(check_paths(b"/pinch64/source.rs", Platform::Windows, &roots).is_ok());
        assert_eq!(cl_trim(Path::new("C:\\a b")), "\"/d1trimfile:C:\\a b\\\\\"");
    }
}
