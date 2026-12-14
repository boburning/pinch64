fn main() {
    println!("cargo:rerun-if-changed=adapter.cpp");
    println!("cargo:rerun-if-changed=../qt/bridge.h");
    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .file("adapter.cpp")
        .compile("qualification_adapter");
    slint_build::compile_with_config(
        "ui/player.slint",
        slint_build::CompilerConfiguration::new().with_debug_info(true),
    )
    .expect("compile qualification UI");
}
