// SPDX-License-Identifier: GPL-3.0-or-later

//! Tiny stand-alone stubs use the active toolchain. No shell, script
//! interpreter or nested Cargo build.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

pub fn binary(root: &Path, fixture: &str, name: &str) -> PathBuf {
    // Keep the writable executable entirely in the compiler child. If a
    // parallel test forks while this process is copying an executable, it
    // can inherit the writer until exec and make our launch fail (ETXTBSY).
    let dir = tempfile::tempdir_in(root).unwrap();
    let built = dir.path().join(format!("stub{}", env::consts::EXE_SUFFIX));
    let src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(fixture);
    let status = Command::new(env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .arg("--edition=2024")
        .arg(src)
        .arg("-o")
        .arg(&built)
        .status()
        .unwrap();
    assert!(status.success());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&built, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let path = root.join(format!("{name}{}", env::consts::EXE_SUFFIX));
    fs::rename(built, &path).unwrap();
    path
}
