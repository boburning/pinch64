// SPDX-License-Identifier: GPL-3.0-or-later

fn main() {
    println!("cargo:rerun-if-changed=csrc/interp.c");
    println!("cargo:rerun-if-changed=csrc/sem.h");
    cc::Build::new()
        .file("csrc/interp.c")
        .compiler("clang")
        .opt_level(2)
        .flag("-ffp-contract=off")
        .flag("-fno-strict-aliasing")
        .flag("-Wno-unused-parameter")
        .compile("hybrid_interp");
}
