//! Links the research runtime: adapted ultramodern/librecomp sources from
//! `E20_RUNTIME_DIR`, this crate's C++ and one game's generated code from
//! `E20_GEN_DIR`. Both directories are private inputs (see README.md).

use std::path::PathBuf;

const ULTRAMODERN: &[&str] = &[
    "error_handling.cpp",
    "extensions.cpp",
    "input.cpp",
    "mesgqueue.cpp",
    "misc_ultra.cpp",
    "renderer_context.cpp",
    "rsp.cpp",
    "scheduling.cpp",
    "threadqueue.cpp",
    "threads.cpp",
    "ultrainit.cpp",
];

const LIBRECOMP: &[&str] = &[
    "cont.cpp",
    "dp.cpp",
    "eep.cpp",
    "euc-jp.cpp",
    "flash.cpp",
    "math_routines.cpp",
    "overlays.cpp",
    "pak.cpp",
    "pi.cpp",
    "print.cpp",
    "ultra_stubs.cpp",
    "ultra_translation.cpp",
    "vi.cpp",
];

fn main() {
    println!("cargo:rerun-if-env-changed=E20_RUNTIME_DIR");
    println!("cargo:rerun-if-env-changed=E20_GEN_DIR");
    println!("cargo:rerun-if-changed=cpp");
    let runtime = PathBuf::from(std::env::var("E20_RUNTIME_DIR").expect("E20_RUNTIME_DIR"));
    let generated = PathBuf::from(std::env::var("E20_GEN_DIR").expect("E20_GEN_DIR"));
    // Regenerated C and local runtime edits must rebuild the host.
    println!(
        "cargo:rerun-if-changed={}",
        generated.join("funcs").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        runtime.join("ultramodern/src").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        runtime.join("librecomp/src").display()
    );

    let includes = [
        runtime.join("ultramodern/include"),
        runtime.join("librecomp/include"),
        runtime.join("librecomp/include/librecomp"),
        runtime.join("librecomp/src"),
        runtime.join("thirdparty"),
        runtime.join("thirdparty/concurrentqueue"),
        runtime.join("thirdparty/o1heap"),
        runtime.join("thirdparty/sse2neon"),
        runtime.join("N64Recomp/include"),
    ];

    let mut cpp = cc::Build::new();
    cpp.cpp(true)
        .std("c++20")
        .opt_level(2)
        .warnings(false)
        .flag("-Wno-unused-parameter")
        .includes(&includes);
    for f in ULTRAMODERN {
        cpp.file(runtime.join("ultramodern/src").join(f));
    }
    for f in LIBRECOMP {
        cpp.file(runtime.join("librecomp/src").join(f));
    }
    // The generated section table is only reachable by including it.
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let sections = out.join("e20_sections.cpp");
    std::fs::write(
        &sections,
        format!(
            "#include \"{}\"\n#include \"librecomp/overlays.hpp\"\n\
             extern \"C\" void e20_register_sections() {{\n\
             recomp::overlays::register_overlays(\
             {{section_table, sizeof(section_table) / sizeof(section_table[0]), num_sections}},\
             {{overlay_sections_by_index, sizeof(overlay_sections_by_index) / sizeof(int)}});\n}}\n\
             extern \"C\" void e20_synthetic_add(uint32_t, recomp_func_t*, uint32_t, uint32_t);\n\
             extern \"C\" void e20_synthetic_register() {{\n\
             for (const auto& s : section_table) for (size_t i = 0; i < s.num_funcs; i++)\n\
             e20_synthetic_add(s.ram_addr + s.funcs[i].offset, s.funcs[i].func, s.rom_addr + s.funcs[i].offset, s.funcs[i].rom_size);\n}}\n",
            generated.join("funcs/recomp_overlays.inl").display()
        ),
    )
    .unwrap();
    cpp.file(&sections);
    cpp.file("cpp/e20_runtime.cpp");
    cpp.file("cpp/e20_interp.cpp");
    cpp.file("cpp/e20_services.cpp");
    cpp.file(generated.join("funcs/lookup.cpp"));
    cpp.compile("e20runtime");

    let mut c = cc::Build::new();
    c.opt_level(2)
        .warnings(false)
        .flag("-fno-strict-aliasing")
        .flag("-Wno-implicit-function-declaration")
        .include(runtime.join("N64Recomp/include"));
    let mut files: Vec<PathBuf> = std::fs::read_dir(generated.join("funcs"))
        .expect("generated funcs")
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "c"))
        .collect();
    files.sort();
    c.files(files);
    c.compile("e20game");
    println!("cargo:rustc-link-lib=stdc++");
}
