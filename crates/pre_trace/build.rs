use laser_engine::shader_build;

fn main() -> shader_build::Result<()> {
    let out = shader_build::output_dir(&[])?;
    println!("cargo:rustc-check-cfg=cfg(shader_debug_info)");
    if shader_build::emits_debug_info(&out) {
        println!("cargo:rustc-cfg=shader_debug_info");
    }
    for (entry, stage) in [
        ("raygen_main", "raygeneration"),
        ("closest_hit_main", "closesthit"),
        ("any_hit_main", "anyhit"),
        ("miss_main", "miss"),
    ] {
        shader_build::compile_entry(
            &out,
            "shaders/first_hit.slang",
            entry,
            stage,
            "spirv_1_5",
            &["-emit-spirv-directly"],
            &format!("{entry}.spv"),
        )?;
        shader_build::compile_entry(
            &out,
            "shaders/first_hit.slang",
            entry,
            stage,
            "spirv_1_5",
            &["-emit-spirv-directly", "-DHOST_ATLAS=1"],
            &format!("host_{entry}.spv"),
        )?;
    }
    Ok(())
}
