fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("fluent".into()).with_debug_info(std::env::var_os("CARGO_FEATURE_WALK").is_some());
    slint_build::compile_with_config("ui/app.slint", config).expect("Slint UI failed to compile");

    // Icon, version information and application manifest (long paths,
    // per-monitor DPI, modern common controls) for cairn.exe.
    println!("cargo:rerun-if-changed=assets/cairn.rc");
    println!("cargo:rerun-if-changed=assets/cairn.ico");
    println!("cargo:rerun-if-changed=assets/cairn.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    embed_resource::compile("assets/cairn.rc", embed_resource::NONE).manifest_optional().expect("Windows resources failed to compile");
}
