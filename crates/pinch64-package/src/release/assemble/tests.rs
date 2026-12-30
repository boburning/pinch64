// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::{
    LINUX, WINDOWS,
    inputs::hex,
    json_bytes,
    release::{digest, history},
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use tempfile::TempDir;

const COMMIT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const RENDERER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const SHORT: &str = "aaaaaaaaaaaa";
const TAG: &str = "v0.1.0-preview.3";
const SOURCE: &str = "pinch64-aaaaaaaaaaaa-source.tar.gz";
const IMAGE: &str = "pinch64-player-aaaaaaaaaaaa-x86_64-unknown-linux-gnu.AppImage";
const EPOCH: u32 = 1_700_000_000;

fn package(path: &Path, manifest: &Value) -> Result<()> {
    let record = if manifest["format"] == SYMBOLS {
        "SYMBOLS.json"
    } else {
        "MANIFEST.json"
    };
    let bytes = json_bytes(manifest)?;
    if path.extension().unwrap() == "zip" {
        let stage = tempfile::tempdir()?;
        fs::write(stage.path().join(record), bytes)?;
        fs::write(stage.path().join("payload"), b"symbols or executable")?;
        archive::write_zip(stage.path(), path, EPOCH)
    } else {
        archive::write_tar(path, EPOCH, 9, |tar| {
            archive::append_bytes(tar, record, EPOCH, 0o644, &bytes)
        })
    }
}

fn source_archive(path: &Path, patch: &str) -> Result<String> {
    let note = source::note(COMMIT, RENDERER);
    let entries = BTreeMap::from([
        (".cargo/config.toml", source::VENDOR),
        ("Cargo.toml", "root"),
        ("Cargo.lock", "lock"),
        ("SOURCE.md", note.as_str()),
        ("crates/pinch64-libretro/Cargo.toml", "core"),
        ("crates/pinch64-player/Cargo.toml", "player"),
        ("crates/pinch64-slint/Cargo.toml", "slint"),
        ("third_party/parallel-rdp-standalone/input", "renderer"),
        ("third_party/rfd-0.18.0/src/lib.rs", patch),
        ("vendor/log-1/lib.rs", "crate"),
    ]);
    let mut expected = Sha256::new();
    archive::write_tar(path, EPOCH, 9, |tar| {
        for (name, content) in entries {
            archive::append_bytes(
                tar,
                &format!("pinch64-{SHORT}/{name}"),
                EPOCH,
                0o644,
                content.as_bytes(),
            )?;
            expected.update(name);
            expected.update([0]);
            expected.update(Sha256::digest(content));
        }
        Ok(())
    })?;
    Ok(hex(&expected.finalize()))
}

fn fixture() -> Result<(TempDir, Args)> {
    let root = tempfile::tempdir()?;
    let inputs: Vec<_> = ["linux", "player-linux", "windows", "player-windows"]
        .map(|name| root.path().join(name))
        .into();
    for dir in &inputs {
        fs::create_dir(dir)?;
    }
    let source = source_archive(&inputs[0].join(SOURCE), "patch")?;
    fs::write(inputs[2].join(SOURCE), b"unrelated source")?;
    for (index, os, target, ext) in [
        (0, "linux", LINUX, "tar.gz"),
        (2, "windows", WINDOWS, "zip"),
    ] {
        let core = inputs[index].join(format!("pinch64_libretro-{SHORT}-{os}-x86_64.zip"));
        let symbols =
            inputs[index].join(format!("pinch64_libretro-{SHORT}-{os}-x86_64-symbols.zip"));
        let player = inputs[index + 1].join(format!("pinch64-player-{SHORT}-{target}.{ext}"));
        let mut manifest = json!({"commit":COMMIT,"target":target,"parallel_rdp_export":RENDERER,"missing_license_texts":[],
            "profile_guided":{"inputs":["cpu.z64"],"profile_text_sha256":"d".repeat(64)}});
        manifest["format"] = json!(CORE);
        manifest["build_id"] = json!(os);
        package(&core, &manifest)?;
        package(
            &symbols,
            &json!({"format":SYMBOLS,"commit":COMMIT,"target":target,"build_id":os}),
        )?;
        manifest["format"] = json!(PLAYER);
        manifest["license"] = json!("GPL-3.0-only");
        manifest["slint"] = json!("1.19.1");
        package(&player, &manifest)?;
        let hash = sha256(&player)?;
        fs::write(
            inputs[index + 1].join(format!(
                "pinch64-player-{SHORT}-{target}.{ext}.source-sha256"
            )),
            format!("{hash} {source}\n"),
        )?;
        if os == "linux" {
            fs::write(inputs[1].join(IMAGE), b"packed player")?;
            let mut sources = BTreeMap::new();
            for name in appimage::PUBLISHED {
                fs::write(inputs[1].join(name), name)?;
                sources.insert(name, digest(name));
            }
            let proof = json!({"player":hash,"image":digest("packed player"),"sources":sources});
            fs::write(
                inputs[1].join(format!("{IMAGE}.inputs.json")),
                json_bytes(&proof)?,
            )?;
        }
    }
    let changes = root.path().join("changes.json");
    fs::write(
        &changes,
        json_bytes(
            &json!({"format":"pinch64-release-changes/v1","tag":TAG,"commit":COMMIT,
        "previous":null,"previous_commit":null,"commits":[{"sha":COMMIT,"message":"Built from a clean checkout"}]}),
        )?,
    )?;
    let out = root.path().join("staging");
    Ok((
        root,
        Args {
            commit: COMMIT.into(),
            tag: TAG.into(),
            changes,
            out,
            inputs,
        },
    ))
}

#[test]
fn exact_nine_assets_round_trip_through_published_release_history() -> Result<()> {
    let (_temp, mut args) = fixture()?;
    let names = args.assemble()?;
    let dir = args.out.join("release");
    assert_eq!(verify(&dir, TAG)?, names);
    assert_eq!(names.len(), 9);
    assert_eq!(
        fs::read(dir.join(&names[4]))?,
        fs::read(args.inputs[0].join(SOURCE))?
    );
    assert!(args.assemble().is_err());
    let mut symbols = archive::read_zip(&dir.join(&names[7]))?;
    for os in ["linux", "windows"] {
        let mut body = String::new();
        symbols
            .by_name(&format!("{os}-x64/payload"))?
            .read_to_string(&mut body)?;
        assert_eq!(body, "symbols or executable");
        let record: Value =
            serde_json::from_reader(symbols.by_name(&format!("{os}-x64/SYMBOLS.json"))?)?;
        assert_eq!(record["build_id"], os);
    }
    let mut assets = Vec::new();
    for name in &names {
        let data = fs::read(dir.join(name))?;
        assets.push(json!({"name":name,"size":data.len(),"digest":format!("sha256:{}",digest(&data)),"state":"uploaded"}));
    }
    let body = fs::read_to_string(dir.join(NOTES))?;
    let publisher = "https://github.com/boburning/pinch64/actions/runs/52/attempts/1";
    let release = json!({"tag_name":TAG,"html_url":"https://example.org","draft":false,"prerelease":true,
        "published_at":"2026-12-01T00:00:00Z","body":format!("{body}\nPublisher: {publisher}\n"),"assets":assets});
    let lookup = |release: &Value| {
        history::published(
            &[json!([release])],
            &mut BTreeMap::from([(TAG.into(), COMMIT.into())]),
        )
    };
    assert_eq!(lookup(&release)?[0].publisher.as_deref(), Some(publisher));
    for (key, value) in [
        ("draft", json!(true)),
        ("prerelease", json!(false)),
        ("published_at", Value::Null),
        ("body", json!(body.repeat(2))),
    ] {
        let mut changed = release.clone();
        changed[key] = value;
        assert!(lookup(&changed)?.is_empty());
    }
    let mut changed = release;
    changed["assets"][0]["digest"] = json!(format!("sha256:{}", "0".repeat(64)));
    assert!(lookup(&changed)?.is_empty());

    args.out = args.out.with_file_name("second");
    args.assemble()?;
    for name in &names {
        assert_eq!(
            sha256(&dir.join(name))?,
            sha256(&args.out.join("release").join(name))?
        );
    }
    fs::write(dir.join("extra"), b"unexpected")?;
    assert!(verify(&dir, TAG).is_err());
    fs::remove_file(dir.join("extra"))?;
    fs::write(dir.join(&names[0]), b"changed")?;
    assert!(verify(&dir, TAG).is_err());
    Ok(())
}

#[test]
fn misplaced_inputs_and_any_stale_receipt_stop_before_staging() -> Result<()> {
    let (_temp, args) = fixture()?;
    for path in [
        args.inputs[0].join(SOURCE),
        args.inputs[1].join(IMAGE),
        args.inputs[1].join(format!("{IMAGE}.inputs.json")),
        args.inputs[1].join(format!(
            "pinch64-player-{SHORT}-{LINUX}.tar.gz.source-sha256"
        )),
        args.inputs[3].join(format!(
            "pinch64-player-{SHORT}-{WINDOWS}.zip.source-sha256"
        )),
        args.inputs[2].join(format!(
            "pinch64_libretro-{SHORT}-windows-x86_64-symbols.zip"
        )),
    ]
    .into_iter()
    .chain(appimage::PUBLISHED.map(|n| args.inputs[1].join(n)))
    {
        let hidden = path.with_file_name("hidden");
        fs::rename(&path, &hidden)?;
        assert!(args.assemble().is_err(), "missing {}", path.display());
        assert!(!args.out.exists());
        fs::rename(hidden, path)?;
    }
    let source = args.inputs[0].join(SOURCE);
    fs::remove_file(&source)?;
    source_archive(&source, "different patch")?;
    assert!(args.assemble().is_err());
    assert!(!args.out.exists());
    Ok(())
}

#[test]
fn identities_licenses_and_training_are_required_before_any_copy() -> Result<()> {
    let (_temp, args) = fixture()?;
    let host = Host::find(&args.inputs, Platform::Windows, SHORT)?;
    for (path, format, key, value) in [
        (&host.player, PLAYER, "commit", json!("a".repeat(39) + "b")),
        (&host.player, PLAYER, "profile_guided", Value::Null),
        (&host.core, CORE, "profile_guided", Value::Null),
        (&host.player, PLAYER, "slint", json!("1.19")),
        (&host.player, PLAYER, "license", json!("GPL-3.0-or-later")),
        (&host.symbols, SYMBOLS, "build_id", json!("other")),
        (&host.core, CORE, "parallel_rdp_export", json!(COMMIT)),
        (&host.core, CORE, "target", json!(LINUX)),
        (&host.core, CORE, "missing_license_texts", json!(["dep"])),
    ] {
        let original = fs::read(path)?;
        let mut data = record(path, format, COMMIT, WINDOWS)?;
        fs::remove_file(path)?;
        data[key] = value;
        package(path, &data)?;
        assert!(host.check(COMMIT).is_err(), "{key}");
        fs::write(path, original)?;
    }
    Ok(())
}
