// SPDX-License-Identifier: GPL-3.0-or-later

use rpkg_config::{Link, PkgConfig};
use std::{env, error::Error, path::Path, process::Command};

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS")? != "linux" {
        return Ok(());
    }

    // Keep the registry source pristine. Only the Linux target selects
    // sdl3-sys/no-link and takes over its static build and link directives.
    let source = Path::new(&env::var_os("OUT_DIR").unwrap()).join("SDL");
    let status = Command::new(env::var_os("CMAKE").unwrap_or_else(|| "cmake".into()))
        .args(["-E", "copy_directory", sdl3_src::SOURCE_DIR])
        .arg(&source)
        .status()?;
    assert!(status.success(), "could not stage SDL");
    for patch in ["pulse-default.patch", "pipewire-disconnect.patch"] {
        println!("cargo:rerun-if-changed={patch}");
        let status = Command::new("git")
            .current_dir(&source)
            .env("GIT_CEILING_DIRECTORIES", source.parent().unwrap())
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .args(["apply", "--no-index", "--whitespace=error-all"])
            .arg(Path::new(&env::var_os("CARGO_MANIFEST_DIR").unwrap()).join(patch))
            .status()?;
        assert!(status.success(), "recheck SDL {patch}");
    }

    let mut config = cmake::Config::new(source);
    config
        .define("SDL_REVISION", sdl3_src::REVISION)
        .define("SDL_STATIC", "ON")
        .define("SDL_SHARED", "OFF")
        .define("CMAKE_INSTALL_LIBDIR", "lib");
    for option in [
        "CAMERA", "DIALOG", "GPU", "HAPTIC", "POWER", "SENSOR", "TRAY", "EXAMPLES", "TESTS",
    ] {
        config.define(format!("SDL_{option}"), "OFF");
    }
    let root = config.build();
    let pc = PkgConfig::open(&root.join("lib/pkgconfig/sdl3.pc"))?;
    for link in pc.libs_with_private(true)? {
        match link {
            Link::SearchLib(path) => println!("cargo:rustc-link-search=native={}", path.display()),
            Link::Lib(path) if path == Path::new("SDL3") => {
                println!("cargo:rustc-link-lib=static=SDL3")
            }
            Link::Lib(path) => println!("cargo:rustc-link-lib={}", path.display()),
            _ => (),
        }
    }
    Ok(())
}
