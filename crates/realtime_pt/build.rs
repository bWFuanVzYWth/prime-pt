fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 与 Slang 的默认包宽度共享唯一配置源；不能让宿主分配量与 Fog/Guide 的 stride 漂移。
    let config = format!(
        "{}/spectrum_config.slangh",
        laser_engine::openpbr::SHADER_DIR
    );
    println!("cargo:rerun-if-changed={config}");
    let source = std::fs::read_to_string(config)?;
    let channels: u32 = source
        .lines()
        .find_map(|line| line.strip_prefix("#define SPECTRAL_CHANNELS "))
        .ok_or("missing default SPECTRAL_CHANNELS")?
        .trim()
        .parse()?;
    if !(3..=9).contains(&channels) {
        return Err("unsupported default SPECTRAL_CHANNELS".into());
    }
    let layout = std::path::PathBuf::from(std::env::var_os("OUT_DIR").ok_or("missing OUT_DIR")?);
    std::fs::write(
        layout.join("fog_layout.rs"),
        format!(
            "/// 游戏默认波长包宽度，与 Slang spectrum_config.slangh 同源。\n\
             pub const SPECTRAL_CHANNELS: u32 = {channels};\n\
             /// 每像素 FP32 透射率及散射光，按 uint4 补齐；默认四通道为 32 B。\n\
             pub const VIEW_FOG_BYTES_PER_PIXEL: u32 = (2 * SPECTRAL_CHANNELS).div_ceil(4) * 16;\n"
        ),
    )?;
    let modules = [
        (atmosphere::SHADER_DIR, "atmosphere_sampling"),
        (atmosphere::SHADER_DIR, "atmosphere_volume"),
        (atmosphere::SHADER_DIR, "atmosphere_view_fog"),
        (atmosphere::SHADER_DIR, "atmosphere_spectrum"),
        (offline_pt::SHADER_DIR, "offline_pt"),
        (mers::SHADER_DIR, "mers"),
        (laser_engine::openpbr::SHADER_DIR, "api"),
        (laser_engine::color::SHADER_DIR, "color"),
        (laser_engine::color::SHADER_DIR, "rgb_spectrum"),
        (laser_engine::color::SHADER_DIR, "visible_wavelengths"),
        (laser_engine::light_tree::SHADER_DIR, "light_tree"),
        (laser_engine::pt::SHADER_DIR, "pt"),
        (laser_engine::shader_math::SHADER_DIR, "math"),
        (laser_engine::sampling::SHADER_DIR, "sampling"),
        (laser_engine::brdf::SHADER_DIR, "brdf"),
    ];
    mc_rt_surface::compile_ray_programs("shaders/path_trace.slang", &modules, true)?;

    #[cfg(feature = "vcm")]
    {
        let mut flags = vec![
            "-I",
            mc_rt_surface::SHADER_DIR,
            "-I",
            vcm::SHADER_DIR,
            "-DOFFLINE_PHOTONS=1",
            "-DACCUMULATE=1",
            "-DSPECTRAL_CHANNELS=1",
            "-DSPECTRAL_STRATEGY=1",
            "-emit-spirv-directly",
        ];
        for (dir, _) in modules {
            flags.extend(["-I", dir]);
        }
        for (entry, stage, suffix) in [
            ("closest_hit_main", "closesthit", "hit"),
            ("miss_main", "miss", "miss"),
            ("any_hit_main", "anyhit", "any_hit"),
            ("raygen_main", "raygeneration", "gather"),
            ("raygen_main", "raygeneration", "emit"),
            ("raygen_main", "raygeneration", "probe"),
        ] {
            let mut mode = flags.clone();
            if suffix == "probe" {
                mode.push("-DPHOTON_PROBE=1");
            } else if suffix == "emit" {
                mode.push("-DPHOTON_EMIT=1");
            }
            laser_engine::shader_build::compile_entry(
                &layout,
                "shaders/offline_vcm.slang",
                entry,
                stage,
                "spirv_1_5",
                &mode,
                &format!("vcm_{suffix}.spv"),
            )?;
        }
    }
    Ok(())
}
