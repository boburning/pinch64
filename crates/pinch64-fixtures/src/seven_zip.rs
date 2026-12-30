// SPDX-License-Identifier: GPL-3.0-or-later

//! Exercise the host reader with real 7-Zip encoders, including unsupported
//! blocks beside readable games. This generator never imports the reader.

use std::{fs, io, path::Path, process::Command};

fn inputs(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir.join("set/empty"))?;
    let mut rom = super::IPL3.to_vec();
    rom.extend((0..=255).cycle().take(4096));
    rom[0x3f] = 1;
    fs::write(dir.join("set/first.z64"), &rom)?;
    rom[0x3f] = 2;
    for pair in rom.as_chunks_mut::<2>().0 {
        pair.swap(0, 1);
    }
    fs::write(dir.join("set/二.v64"), rom)?;
    let lines = (0..900).map(|n| format!("line {n}\n")).collect::<String>();
    fs::write(dir.join("notes.txt"), lines)?;
    fs::write(dir.join("empty.txt"), [])?;
    fs::write(
        dir.join("tool.bin"),
        (0u8..=255).cycle().take(5120).collect::<Vec<_>>(),
    )
}

// Each append starts another block. Preserve the explicit codec and coder
// graph for that block, even when it cannot contain the chosen game.
const ARCHIVES: &[(&str, &[&[&str]])] = &[
    ("solid.7z", &[&["notes.txt", "empty.txt", "set"]]),
    (
        "separate.7z",
        &[&["-m0=lzma", "-ms=off", "notes.txt", "set/first.z64"]],
    ),
    (
        "stored.7z",
        &[&["-m0=copy", "-mhc=off", "notes.txt", "set/first.z64"]],
    ),
    (
        "filtered.7z",
        &[
            &["-m0=bcj", "-m1=lzma2", "tool.bin"],
            &["-m0=lzma2", "set/first.z64"],
        ],
    ),
    (
        "filtered-game.7z",
        &[&["-m0=bcj", "-m1=lzma2", "set/first.z64"]],
    ),
    (
        "mixed.7z",
        &[
            &[
                "-m0=bcj2", "-m1=lzma", "-m2=lzma", "-m3=lzma", "-mb0s0:1", "-mb0s1:2", "-mb0s2:3",
                "tool.bin",
            ],
            &["-m0=lzma", "set/first.z64"],
            &["-m0=lzma2", "set/二.v64"],
        ],
    ),
    (
        "unreadable-game.7z",
        &[&["-m0=ppmd", "set/二.v64"], &["-m0=lzma2", "set/first.z64"]],
    ),
    ("password.7z", &[&["-psecret", "-mhe=on", "set/first.z64"]]),
];

pub fn generate(out: &Path) -> io::Result<()> {
    fs::create_dir_all(out)?;
    if fs::read_dir(out)?.next().transpose()?.is_some() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "use an empty output directory",
        ));
    }
    let dir = tempfile::tempdir_in(out)?;
    inputs(dir.path())?;
    for &(name, blocks) in ARCHIVES {
        for &args in blocks {
            let status = Command::new("7z")
                .current_dir(dir.path())
                .args(["a", "-bd", "-bso0", "-mmt=1", name])
                .args(args)
                .status()?;
            if !status.success() {
                return Err(io::Error::other(format!(
                    "7z failed for {name} with {status}"
                )));
            }
        }
    }
    for &(name, _) in ARCHIVES {
        fs::rename(dir.path().join(name), out.join(name))?;
    }
    dir.close()
}

#[test]
fn games_have_distinct_revisions_and_opposite_byte_order() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    inputs(dir.path())?;
    let first = fs::read(dir.path().join("set/first.z64"))?;
    let second = fs::read(dir.path().join("set/二.v64"))?;
    assert_eq!(first.len(), 8192);
    assert_eq!(second.len(), 8192);
    assert_eq!(first[0x3f], 1);
    assert_eq!(second[0x3e], 2);
    for i in (0..first.len()).filter(|&i| i != 0x3f) {
        assert_eq!(first[i], second[i ^ 1]);
    }
    assert_eq!(
        generate(dir.path()).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    Ok(())
}
