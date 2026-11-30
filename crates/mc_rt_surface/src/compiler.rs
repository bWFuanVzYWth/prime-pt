use laser_engine::shader_build;

/// 共享 Slang 模块的搜索目录。
pub const SHADER_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/shaders");
/// 为调用方的 first_hit.slang 编译游戏与回放共用的光追入口。
pub fn compile() -> shader_build::Result<()> {
    compile_program(
        "shaders/first_hit.slang",
        &[(laser_engine::color::SHADER_DIR, "color")],
    )
}
/// 为指定渲染入口编译独立的四阶段管线，并跟踪导入的引擎模块。
pub fn compile_program(source: &str, modules: &[(&str, &str)]) -> shader_build::Result<()> {
    let out = shader_build::output_dir(modules)?;
    let mut options = vec!["-I", SHADER_DIR, "-emit-spirv-directly"];
    for &(dir, _) in modules {
        options.extend(["-I", dir]);
    }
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
            source,
            entry,
            stage,
            "spirv_1_5",
            &options,
            &format!("{entry}.spv"),
        )?;
    }
    options.push(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/shaders/opacity_micromap.slang"
    ));
    for (entry, stage) in [("raygen_main", "raygeneration"), ("any_hit_main", "anyhit")] {
        shader_build::compile_entry(
            &out,
            source,
            entry,
            stage,
            "spirv_1_5",
            &options,
            &format!("{entry}_omm.spv"),
        )?;
    }
    Ok(())
}
