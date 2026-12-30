// SPDX-License-Identifier: GPL-3.0-or-later
//! The runtime is a type 2 ELF prefix. Inspect the image after this prefix
//! with unsquashfs before allowing a boot of the same private file.

use super::*;
use crate::{
    check,
    inputs::{hex, relative_name},
    platform::Platform,
    player, stage,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read,
    os::unix::fs::PermissionsExt,
    process::{Command, Stdio},
};
use walkdir::WalkDir;

const LIMIT: usize = 8 << 20;
const LICENSES: &str = "licenses/AppImage-runtime";
const LINKS: [(&str, &str); 2] = [("AppRun", "bin/pinch64"), (".DirIcon", "pinch64.svg")];

fn elf_size(data: &[u8]) -> Result<usize> {
    // Mirror runtime.c. The last section can end after the section table.
    ensure!(
        data.len() >= 64 && &data[..6] == b"\x7fELF\x02\x01" && &data[8..11] == b"AI\x02",
        "expected a little-endian ELF64 type 2 runtime"
    );
    let word = |i| u16::from_le_bytes([data[i], data[i + 1]]) as usize;
    let wide = |i| -> Result<usize> {
        Ok(usize::try_from(u64::from_le_bytes(
            data[i..i + 8].try_into()?,
        ))?)
    };
    let (offset, size, count) = (wide(0x28)?, word(0x3a), word(0x3c));
    let end = size
        .checked_mul(count)
        .and_then(|n| n.checked_add(offset))
        .context("ELF size overflow")?;
    ensure!(
        count > 0 && size >= 0x28 && end <= data.len(),
        "missing or truncated section headers"
    );
    let last = end - size;
    let section = wide(last + 0x18)?
        .checked_add(wide(last + 0x20)?)
        .context("ELF section overflow")?;
    Ok(end.max(section))
}

fn extract(package: &Path, offset: usize, dest: &Path) -> Result<()> {
    check(
        Command::new("unsquashfs")
            .args([
                "-q",
                "-no-progress",
                "-no-xattrs",
                "-strict-errors",
                "-o",
                &offset.to_string(),
                "-d",
            ])
            .arg(dest)
            .arg(package)
            .stdout(Stdio::null()),
    )
}

fn extra_files() -> BTreeSet<String> {
    let mut extras = BTreeSet::from(["pinch64.desktop".to_owned(), "pinch64.svg".to_owned()]);
    for name in
        RECORDS
            .into_iter()
            .chain(["README.md", "RUNTIME.cdx.json", "type2-runtime.LICENSE"])
    {
        extras.insert(format!("{LICENSES}/{name}"));
    }
    for source in &SOURCES {
        extras.insert(format!("{LICENSES}/{}.{}", source.name, source.text));
    }
    extras
}

fn payload(root: &Path, digest: &str) -> Result<Value> {
    let mut links = BTreeMap::from(LINKS);
    let mut extras = extra_files();
    let mut seen = BTreeSet::new();
    let mut files = json!({});
    let mut manifest = None;
    for item in WalkDir::new(root).min_depth(1) {
        let item = item?;
        let path = item.path();
        let name = relative_name(path.strip_prefix(root)?)?;
        ensure!(
            seen.insert(name.to_lowercase()),
            "duplicate image path {name}"
        );
        if let Some(expected) = links.remove(name.as_str()) {
            ensure!(
                item.file_type().is_symlink() && fs::read_link(path)?.as_os_str() == expected,
                "incorrect AppImage link {name}"
            );
        } else if !item.file_type().is_dir() {
            regular(path)?;
            if extras.remove(&name) {
                ensure!(path.metadata()?.len() > 0, "empty AppImage file {name}");
                if name == format!("{LICENSES}/runtime.json") {
                    let record: Value = serde_json::from_slice(&fs::read(path)?)?;
                    ensure!(
                        record["sha256"] == digest,
                        "runtime differs from build record"
                    );
                }
            } else if name == "MANIFEST.json" {
                manifest = Some(serde_json::from_slice(&fs::read(path)?)?);
            } else {
                files[&name] = stage::file_info(path)?;
            }
        }
    }
    ensure!(
        links.is_empty() && extras.is_empty(),
        "missing AppImage links or files {links:?} {extras:?}"
    );
    let info = manifest.context("missing player manifest")?;
    player::validate(&info, Platform::Linux, &files)?;
    Ok(info)
}

pub(crate) fn inspect(package: &Path, dest: &Path) -> Result<Value> {
    fs::create_dir(dest)?;
    let private = dest.join("Pinch64.AppImage");
    let mut out = File::create_new(&private)?;
    std::io::copy(&mut File::open(package)?, &mut out)?;
    drop(out);
    let mut head = Vec::new();
    File::open(&private)?
        .take(LIMIT as u64)
        .read_to_end(&mut head)?;
    let offset = elf_size(&head)?;
    ensure!(offset < head.len(), "missing image or oversized runtime");
    let scratch = tempfile::tempdir_in(dest)?;
    let root = scratch.path().join("image");
    extract(&private, offset, &root)?;
    let info = payload(&root, &hex(&Sha256::digest(&head[..offset])))?;
    fs::set_permissions(&private, fs::Permissions::from_mode(0o755))?;
    Ok(info)
}

fn normalize(root: &Path) -> Result<BTreeMap<String, &'static str>> {
    let mut permissions = BTreeMap::new();
    for item in WalkDir::new(root) {
        let item = item?;
        let path = item.path();
        let (mode, display) = if item.file_type().is_symlink() {
            (None, "lrwxrwxrwx")
        } else if item.file_type().is_dir() {
            (Some(0o755), "drwxr-xr-x")
        } else if item.file_type().is_file() {
            if path.metadata()?.permissions().mode() & 0o111 == 0 {
                (Some(0o644), "-rw-r--r--")
            } else {
                (Some(0o755), "-rwxr-xr-x")
            }
        } else {
            anyhow::bail!("unexpected entry {}", path.display());
        };
        if let Some(mode) = mode {
            fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
        }
        if path != root {
            permissions.insert(relative_name(path.strip_prefix(root)?)?, display);
        }
    }
    Ok(permissions)
}

fn verify_metadata(
    image: &Path,
    offset: usize,
    epoch: u32,
    mut expected: BTreeMap<String, &str>,
) -> Result<()> {
    let listing = crate::output(
        Command::new("unsquashfs")
            .args([
                "-q",
                "-no-progress",
                "-o",
                &offset.to_string(),
                "-lln",
                "-UTC",
                "-d",
                "",
            ])
            .arg(image),
    )?;
    // Unsquashfs prints numeric owners and UTC timestamps to the minute.
    let date = time::OffsetDateTime::from_unix_timestamp(epoch.into())?;
    let stamp = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        date.year(),
        u8::from(date.month()),
        date.day(),
        date.hour(),
        date.minute()
    );
    let row = regex::Regex::new(r"^(\S+)\s+(\S+)\s+\S+\s+([0-9-]+ [0-9:]+)\s+(.+)$")?;
    for line in listing.lines() {
        let Some(fields) = row.captures(line) else {
            continue;
        };
        let name = fields[4].split(" -> ").next().unwrap().trim_matches('/');
        if name.is_empty() {
            continue;
        }
        ensure!(
            expected.remove(name) == Some(&fields[1]) && &fields[2] == "0/0" && fields[3] == stamp,
            "unexpected mode, ownership or timestamp in image listing {line:?}"
        );
    }
    ensure!(
        expected.is_empty(),
        "missing entries in image listing: {:?}",
        expected.keys().take(5).collect::<Vec<_>>()
    );
    Ok(())
}

pub(super) fn pack(
    player: &Path,
    runtime: &Path,
    licenses: &notices::Files,
    work: &Path,
) -> Result<PathBuf> {
    use std::{io::Write, os::unix::fs::symlink};
    fs::create_dir(work)?;
    let app = work.join("AppDir");
    let info = crate::verify::unpack(player, &app)?;
    let epoch = u32::try_from(
        info["source_date_epoch"]
            .as_u64()
            .context("missing player epoch")?,
    )?;
    let root = stage::Stage { path: app.clone() };
    for (name, target) in LINKS {
        symlink(target, app.join(name))?;
    }
    root.put(
        "pinch64.desktop",
        include_bytes!("../../../../tools/package/appimage/pinch64.desktop"),
    )?;
    root.put(
        "pinch64.svg",
        include_bytes!("../../../../tools/package/appimage/pinch64.svg"),
    )?;
    for (name, contents) in licenses {
        root.put(&format!("{LICENSES}/{name}"), contents)?;
    }
    let modes = normalize(&app)?;
    let image = work.join("image.squashfs");
    check(
        Command::new("mksquashfs")
            .arg(&app)
            .arg(&image)
            .args([
                "-comp",
                "zstd",
                "-b",
                "1M",
                "-all-root",
                "-no-xattrs",
                "-noappend",
                "-reproducible",
                "-quiet",
                "-no-progress",
                "-mkfs-time",
                &epoch.to_string(),
                "-all-time",
                &epoch.to_string(),
                "-processors",
                &super::jobs().to_string(),
            ])
            .env_remove("SOURCE_DATE_EPOCH"),
    )?;
    let head = fs::read(runtime.join(runtime::BINARY))?;
    ensure!(
        head.len() < LIMIT && elf_size(&head)? == head.len(),
        "expected the exact runtime without trailing bytes"
    );
    let path = work.join("Pinch64.AppImage");
    let mut out = File::create_new(&path)?;
    out.write_all(&head)?;
    std::io::copy(&mut File::open(image)?, &mut out)?;
    out.set_permissions(fs::Permissions::from_mode(0o755))?;
    drop(out);
    let readback = work.join("readback");
    extract(&path, head.len(), &readback)?;
    check(
        Command::new("diff")
            .args(["-r", "--no-dereference"])
            .arg(app)
            .arg(&readback),
    )?;
    ensure!(
        payload(&readback, &hex(&Sha256::digest(&head)))? == info,
        "player manifest changed while packing"
    );
    verify_metadata(&path, head.len(), epoch, modes)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn runtime() -> Vec<u8> {
        let mut data = vec![0; 132];
        data[..6].copy_from_slice(b"\x7fELF\x02\x01");
        data[8..11].copy_from_slice(b"AI\x02");
        data[0x28..0x30].copy_from_slice(&68u64.to_le_bytes());
        data[0x3a..0x3c].copy_from_slice(&64u16.to_le_bytes());
        data[0x3c..0x3e].copy_from_slice(&1u16.to_le_bytes());
        data[64..68].copy_from_slice(b"code");
        data[92..100].copy_from_slice(&64u64.to_le_bytes());
        data[100..108].copy_from_slice(&4u64.to_le_bytes());
        data
    }

    #[test]
    fn runtime_boundary_uses_the_later_of_the_table_and_final_section() -> Result<()> {
        let mut image = runtime();
        assert_eq!(elf_size(&image)?, image.len());
        for size in [0, 4, 11, 63, image.len() - 1] {
            assert!(elf_size(&image[..size]).is_err());
        }
        for index in [0, 4, 5, 8] {
            let mut bad = runtime();
            bad[index] ^= 0xff;
            assert!(elf_size(&bad).is_err());
        }
        image[92..100].copy_from_slice(&200u64.to_le_bytes());
        image[100..108].copy_from_slice(&1000u64.to_le_bytes());
        assert_eq!(elf_size(&image)?, 1200);
        image[100..108].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(elf_size(&image).is_err());
        Ok(())
    }

    fn extras() -> notices::Files {
        let mut files = notices::Files::new();
        for name in extra_files() {
            if let Some(text) = name.strip_prefix(&format!("{LICENSES}/")) {
                files.insert(text.into(), name.as_bytes().to_vec());
            }
        }
        files.insert(
            "runtime.json".into(),
            crate::json_bytes(&json!({"sha256":hex(&Sha256::digest(runtime()))})).unwrap(),
        );
        files
    }

    #[test]
    fn image_payload_requires_exact_links_and_runtime_identity() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let original =
            crate::verify::fixtures::package(tmp.path(), Platform::Linux, |_, _| Ok(()))?;
        let app = tmp.path().join("tree");
        let info = crate::verify::unpack(&original, &app)?;
        let stage = stage::Stage { path: app.clone() };
        for (name, data) in extras() {
            stage.put(&format!("{LICENSES}/{name}"), data)?;
        }
        stage.put("pinch64.desktop", "desktop")?;
        stage.put("pinch64.svg", "icon")?;
        for (name, target) in LINKS {
            symlink(target, app.join(name))?;
        }
        let digest = hex(&Sha256::digest(runtime()));
        assert_eq!(payload(&app, &digest)?, info);
        assert!(payload(&app, "other").is_err());
        symlink("bin/pinch64", app.join("alias"))?;
        assert!(payload(&app, &digest).is_err());
        fs::remove_file(app.join("alias"))?;
        fs::remove_file(app.join("AppRun"))?;
        assert!(payload(&app, &digest).is_err());
        symlink("../pinch64", app.join("AppRun"))?;
        assert!(payload(&app, &digest).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "requires squashfs-tools and diff"]
    fn squashfs_round_trip_keeps_modes_owners_times_inventory_and_runtime() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let original = crate::verify::fixtures::package(dir, Platform::Linux, |_, _| Ok(()))?;
        fs::write(dir.join(runtime::BINARY), runtime())?;
        let first = pack(&original, dir, &extras(), &dir.join("one"))?;
        let second = pack(&original, dir, &extras(), &dir.join("another directory"))?;
        assert_eq!(sha256(&first)?, sha256(&second)?);
        let private = dir.join("installed");
        inspect(&first, &private)?;
        assert_eq!(sha256(&first)?, sha256(&private.join("Pinch64.AppImage"))?);
        let mut bytes = fs::read(&second)?;
        bytes[65] ^= 0x10;
        fs::write(&second, bytes)?;
        assert!(inspect(&second, &dir.join("changed")).is_err());
        Ok(())
    }
}
