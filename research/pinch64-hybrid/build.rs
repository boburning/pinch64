// SPDX-License-Identifier: GPL-3.0-or-later

fn main() {
    println!("cargo:rerun-if-changed=csrc");
    cc::Build::new()
        .file("csrc/interp.c")
        .file("csrc/observed.c")
        .file("csrc/rsp_interp.c")
        .compiler("clang")
        .opt_level(2)
        .flag("-march=x86-64-v2")
        .flag("-ffp-contract=off")
        .flag("-fno-strict-aliasing")
        .flag("-Wno-unused-parameter")
        .compile("hybrid_interp");
}
