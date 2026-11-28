use laser_engine::shader_build;

fn main() -> shader_build::Result<()> {
    let out = shader_build::output_dir(&[])?;
    println!("cargo:rustc-check-cfg=cfg(shader_debug_info)");
    if shader_build::emits_debug_info(&out) {
        println!("cargo:rustc-cfg=shader_debug_info");
    }
    shader_build::compile_entry(
        &out,
        "shaders/live_display.slang",
        "display_main",
        "compute",
        "spirv_1_5",
        &["-emit-spirv-directly"],
        "display.spv",
    )?;
    Ok(())
}
