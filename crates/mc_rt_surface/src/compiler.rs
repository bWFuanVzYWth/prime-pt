use laser_engine::shader_build;

/// 共享 Slang 头文件的绝对目录，可传给其它渲染器的 Slang 包含路径。
pub const SHADER_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/shaders");
/// 为调用方的 first_hit.slang 编译游戏与回放共用的光追入口。
pub fn compile() -> shader_build::Result<()> {
    let out = shader_build::output_dir(&[])?;
    println!("cargo:rustc-check-cfg=cfg(shader_debug_info)");
    if shader_build::emits_debug_info(&out) {
        println!("cargo:rustc-cfg=shader_debug_info");
    }
    println!("cargo:rerun-if-changed={SHADER_DIR}");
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
            &["-I", SHADER_DIR, "-emit-spirv-directly"],
            &format!("{entry}.spv"),
        )?;
    }
    Ok(())
}
