// SPDX-License-Identifier: GPL-3.0-or-later

use rpkg_config::{Link, PkgConfig};
use std::{env, error::Error, fs, path::Path, process::Command};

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
    patch_pulse(&source)?;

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

fn patch_pulse(source: &Path) -> std::io::Result<()> {
    let path = source.join("src/audio/pulseaudio/SDL_pulseaudio.c");
    let mut code = fs::read_to_string(&path)?;
    // PulseAudio can report no default for either direction independently.
    // Clear the remembered path too, so a same-name replacement is detected.
    for kind in ["sink", "source"] {
        let old = format!("if (!default_{kind}_path ||");
        assert_eq!(
            code.matches(&old).count(),
            1,
            "recheck SDL PulseAudio patch"
        );
        let new = format!(
            "// Modified by Pinch64 for absent PulseAudio defaults.
    if (!i || !i->default_{kind}_name) {{
        SDL_free(default_{kind}_path);
        default_{kind}_path = NULL;
        default_{kind}_changed = false;
    }} else {old}"
        );
        code = code.replace(&old, &new);

        // The hotplug thread releases the Pulse lock during device lookup.
        // A retry from that lookup must not revive a flag we just cleared.
        let flag = format!("default_{kind}_changed");
        let old = format!("{flag} = ({flag} || check_default_{kind});");
        assert_eq!(code.matches(&old).count(), 1, "recheck SDL hotplug patch");
        let new = format!("{flag} = default_{kind}_path && ({flag} || check_default_{kind});");
        code = code.replace(&old, &new);
    }
    fs::write(path, code)
}
