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
    compile_ray_programs(source, modules, false)
}

/// 编译标准光追程序，并按需为同一积分器附加浮点累积输出。
pub fn compile_ray_programs(
    source: &str,
    modules: &[(&str, &str)],
    accumulate: bool,
) -> shader_build::Result<()> {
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
    let compile = |entry: &str, stage, suffix: &str, options: &[&str]| {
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
    if accumulate {
        let mut fog = options.clone();
        fog.push("-DVIEW_FOG_PASS=1");
        compile("closest_hit_main", "closesthit", "_fog", &fog)?;
        compile("miss_main", "miss", "_fog", &fog)?;
        let mut guides = options.clone();
        guides.push("-DOPTICAL_GUIDES=1");
        compile("closest_hit_main", "closesthit", "_guides", &guides)?;
        compile("miss_main", "miss", "_guides", &guides)?;
        let mut hdr = options.clone();
        hdr.push("-DACCUMULATE=1");
        compile("closest_hit_main", "closesthit", "_hdr", &hdr)?;
    }
    compile("miss_main", "miss", "", &options)?;
    for (omm, suffix, ser_suffix) in [(false, "", "_ser"), (true, "_omm", "_omm_ser")] {
        if omm {
            options.push(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/shaders/opacity_micromap.slang"
            ));
        }
        compile("any_hit_main", "anyhit", suffix, &options)?;

        if accumulate {
            for (offline, rr, extra) in [
                (false, false, "_fog"),
                (true, false, "_fog_hdr"),
                (false, true, "_fog_rr"),
                (true, true, "_fog_hdr_rr"),
            ] {
                let mut fog = options.clone();
                fog.push("-DVIEW_FOG_PASS=1");
                if offline {
                    fog.push("-DACCUMULATE=1");
                }
                if rr {
                    fog.push("-DRR_COLOR=1");
                }
                compile(
                    "raygen_main",
                    "raygeneration",
                    &format!("{suffix}{extra}"),
                    &fog,
                )?;
            }
            let mut guides = options.clone();
            guides.push("-DOPTICAL_GUIDES=1");
            compile(
                "raygen_main",
                "raygeneration",
                &format!("{suffix}_guides"),
                &guides,
            )?;
        }
        let mut ser = options.clone();
        ser.extend([
            "-DMATERIAL_SER=1",
            "-capability",
            "spvShaderInvocationReorderEXT",
        ]);
        for (name, flags) in [(suffix, &options), (ser_suffix, &ser)] {
            compile("raygen_main", "raygeneration", name, flags)?;
            if accumulate {
                let mut rr = flags.clone();
                rr.push("-DRR_COLOR=1");
                compile("raygen_main", "raygeneration", &format!("{name}_rr"), &rr)?;
                rr.push("-DACCUMULATE=1");
                compile(
                    "raygen_main",
                    "raygeneration",
                    &format!("{name}_hdr_rr"),
                    &rr,
                )?;
                let mut hdr = flags.clone();
                hdr.push("-DACCUMULATE=1");
                compile("raygen_main", "raygeneration", &format!("{name}_hdr"), &hdr)?;
                for (output, flag) in [("hdr", "-DACCUMULATE=1"), ("rr", "-DRR_COLOR=1")] {
                    for (lane, define) in
                        [(0, "-DPRIMARY_SPLIT_LANE=0"), (1, "-DPRIMARY_SPLIT_LANE=1")]
                    {
                        let mut split = flags.clone();
                        split.extend([flag, define]);
                        compile(
                            "raygen_main",
                            "raygeneration",
                            &format!("{name}_primary{lane}_{output}"),
                            &split,
                        )?;
                    }
                }
            }
        }
    }
    Ok(())
}
