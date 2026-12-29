// SPDX-License-Identifier: GPL-3.0-or-later

#[path = "build/rsp.rs"]
mod rsp;

fn main() {
    rsp::prepare();
    println!("cargo:rerun-if-changed=csrc/interp.c");
    println!("cargo:rerun-if-changed=csrc/sem.h");
    println!("cargo:rerun-if-changed=csrc/rsp_interp.c");
    println!("cargo:rerun-if-changed=csrc/rsp.h");
    let mut build = cc::Build::new();
    build
        .compiler("clang")
        .opt_level(2)
        .flag("-ffp-contract=off")
        .flag("-fno-strict-aliasing")
        .flag("-Wno-unused-parameter");
    build.clone().file("csrc/interp.c").compile("hybrid_interp");
    // Only the RSP translation unit requires these instructions. Its Rust
    // entry checks the host before calling even the layout probe.
    build
        .file("csrc/rsp_interp.c")
        .flag("-msse4.1")
        .compile("hybrid_rsp_interp");
}
