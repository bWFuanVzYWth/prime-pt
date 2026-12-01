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
    let compiled: Vec<_> = modules
        .iter()
        .copied()
        .filter(|(dir, name)| {
            std::path::Path::new(dir)
                .join(format!("{name}.slang-module"))
                .exists()
        })
        .collect();
    for module in modules.iter().filter(|module| !compiled.contains(module)) {
        println!("cargo:rerun-if-changed={}", module.0);
    }
    let out = shader_build::output_dir(&compiled)?;
    let mut options = vec!["-I", SHADER_DIR, "-emit-spirv-directly"];
    for &(dir, _) in modules {
        options.extend(["-I", dir]);
    }
    println!("cargo:rustc-check-cfg=cfg(shader_debug_info)");
    if shader_build::emits_debug_info(&out) {
        println!("cargo:rustc-cfg=shader_debug_info");
    }
    println!("cargo:rerun-if-changed={SHADER_DIR}");
    let compile = |entry: &str, stage, suffix, options: &[&str]| {
        shader_build::compile_entry(
            &out,
            source,
            entry,
            stage,
            "spirv_1_5",
            options,
            &format!("{entry}{suffix}.spv"),
        )
    };
    compile("closest_hit_main", "closesthit", "", &options)?;
    compile("miss_main", "miss", "", &options)?;
    for (omm, suffix, ser_suffix) in [(false, "", "_ser"), (true, "_omm", "_omm_ser")] {
        if omm {
            options.push(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/shaders/opacity_micromap.slang"
            ));
        }
        compile("any_hit_main", "anyhit", suffix, &options)?;
        compile("raygen_main", "raygeneration", suffix, &options)?;
        let mut ser = options.clone();
        ser.extend([
            "-DMATERIAL_SER=1",
            "-capability",
            "spvShaderInvocationReorderEXT",
        ]);
        compile("raygen_main", "raygeneration", ser_suffix, &ser)?;
    }
    Ok(())
}
