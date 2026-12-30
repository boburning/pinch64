// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use serde_json::json;
use std::{
    fs,
    io::Cursor,
    os::unix::fs::{PermissionsExt, symlink},
    process::{Command, Stdio},
};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

#[test]
fn validated_catalog_needs_relative_printable_components_and_lowercase_hashes() {
    let sha = digest(b"fixture");
    for name in [
        "roms/n64/demo.z64",
        "bios/subdir/file.bin",
        "pinch64-testing/health.txt",
    ] {
        let doc = json!({name:sha});
        assert_eq!(
            parse_catalog(&serde_json::to_vec(&doc).unwrap()).unwrap()[name],
            sha
        );
    }
    for name in [
        "",
        "unrelated/file",
        "roms/",
        "roms/../bad",
        "roms/.hidden",
        "roms/zero//bad",
        "roms/secret\\path",
        "bios/row\n2",
        "bios/hidden\u{202e}",
    ] {
        let doc = json!({name:sha});
        assert!(
            parse_catalog(&serde_json::to_vec(&doc).unwrap()).is_err(),
            "{name}"
        );
    }
    for invalid in [
        json!({ "roms/x": sha.to_ascii_uppercase()}),
        json!({"bios/y":null}),
        json!([]),
    ] {
        assert!(parse_catalog(&serde_json::to_vec(&invalid).unwrap()).is_err());
    }
    let repeated = format!(r#"{{"roms/x":"{sha}","roms/x":"{sha}"}}"#);
    assert!(parse_catalog(repeated.as_bytes()).is_err());
}

#[test]
fn redirecting_the_cache_or_using_a_shared_directory_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    fs::create_dir(checkout.path().join(".git")).unwrap();
    let link = home.path().join(".cache");
    symlink(checkout.path(), &link).unwrap();
    assert!(private_cache(home.path()).is_err());
    assert!(!checkout.path().join("pinch64").exists());
    fs::remove_file(&link).unwrap();
    let cache = private_cache(home.path()).unwrap();
    assert_eq!(cache.metadata().unwrap().mode() & 0o777, 0o700);
    fs::set_permissions(&cache, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(private_cache(home.path()).is_err());
    fs::remove_dir(&cache).unwrap();
    symlink(checkout.path(), &cache).unwrap();
    assert!(private_cache(home.path()).is_err());
}

fn zip_payload(names: &[&str], method: CompressionMethod) -> Vec<u8> {
    let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(method);
    archive.add_directory("folder/", options).unwrap();
    for name in names {
        archive.start_file(*name, options).unwrap();
        archive.write_all(b"fixture").unwrap();
    }
    archive.finish().unwrap().into_inner()
}

#[test]
fn zip_member_name_supplies_only_a_checked_suffix_and_never_a_destination() {
    let dir = tempfile::tempdir().unwrap();
    let cache = private_cache(dir.path()).unwrap();
    let prepare_archive = |data: &[u8]| {
        let hash = digest(data);
        fs::write(cache.join(format!("{hash}.source")), data).unwrap();
        prepare(&cache, "roms/sample.zip", &hash, true)
    };
    for method in [CompressionMethod::Stored, CompressionMethod::Deflated] {
        let bytes = zip_payload(&["../../escape.GB"], method);
        let output = prepare_archive(&bytes).unwrap();
        assert_eq!(output, cache.join(format!("{}.gb", digest(&bytes))));
        assert_eq!(fs::read(&output).unwrap(), b"fixture");
        assert_eq!(output.metadata().unwrap().mode() & 0o777, 0o600);
        assert!(!dir.path().join(".cache/escape.GB").exists());
    }
    let mut bad = zip_payload(&["same.gb", "copy.gb"], CompressionMethod::Stored);
    assert!(prepare_archive(&bad).is_err());
    while let Some(index) = bad.windows(7).position(|w| w == b"copy.gb") {
        bad[index..index + 7].copy_from_slice(b"same.gb");
    }
    assert!(prepare_archive(&bad).is_err());
    let mut corrupt = zip_payload(&["a.gb"], CompressionMethod::Stored);
    let index = corrupt.windows(7).position(|w| w == b"fixture").unwrap();
    corrupt[index] = 0;
    assert!(prepare_archive(&corrupt).is_err());
    assert!(prepare_archive(&zip_payload(&["a.exe"], CompressionMethod::Deflated)).is_err());
}

#[test]
fn single_7z_payload_and_explicit_directory_when_the_optional_tool_is_installed() {
    let Ok(exe) = which::which("7zz").or_else(|_| which::which("7z")) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("folder");
    fs::create_dir(&folder).unwrap();
    let pack = |name: &str| {
        assert!(
            Command::new(&exe)
                .args(["a", name, "folder"])
                .current_dir(dir.path())
                .stdout(Stdio::null())
                .status()
                .unwrap()
                .success()
        );
        archive::seven(&dir.path().join(name))
    };
    fs::write(folder.join("test data.z64"), b"fixture").unwrap();
    assert_eq!(pack("one.7z").unwrap(), ("z64".into(), b"fixture".to_vec()));
    fs::write(folder.join("second.z64"), b"other").unwrap();
    assert!(pack("multi.7z").is_err());
}
