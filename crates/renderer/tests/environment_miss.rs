//! 实际 miss ABI 与移前/移后的雾数学比较；只输出误差，不依赖曝光或最终 PNG。
use laser_engine::vulkan::{RayDispatch, RayOutput, RayProgram, TriangleInstance, TriangleScene};
use prime_renderer::Result;

fn compile(
    source: &str,
    suffix: &str,
    channels: u32,
    strategy: u32,
    with_miss: bool,
) -> Result<Vec<u8>> {
    let output = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{suffix}.spv"));
    let mut command =
        std::process::Command::new(std::env::var_os("SLANGC").unwrap_or_else(|| "slangc".into()));
    command.args([
        source,
        "-target",
        "spirv",
        "-profile",
        "spirv_1_5",
        "-entry",
        "raygen_main",
        "-stage",
        "raygeneration",
        "-emit-spirv-directly",
        "-fvk-use-entrypoint-name",
        "-O3",
        "-g0",
    ]);
    if with_miss {
        command.args([
            "-entry",
            "miss_main",
            "-stage",
            "miss",
            "-entry",
            "closest_hit_main",
            "-stage",
            "closesthit",
        ]);
    }
    for directory in [
        ".",
        voxel_pt::SHADER_DIR,
        voxel_surface::SHADER_DIR,
        voxel_material::SHADER_DIR,
        atmosphere::SHADER_DIR,
        laser_engine::sampling::SHADER_DIR,
        laser_engine::openpbr::SHADER_DIR,
        laser_engine::color::SHADER_DIR,
        laser_engine::light_tree::SHADER_DIR,
        laser_engine::pt::SHADER_DIR,
        laser_engine::shader_math::SHADER_DIR,
        laser_engine::brdf::SHADER_DIR,
    ] {
        command.args(["-I", directory]);
    }
    let result = command
        .arg(format!("-DSPECTRAL_CHANNELS={channels}"))
        .arg(format!("-DSPECTRAL_STRATEGY={strategy}"))
        .arg("-o")
        .arg(&output)
        .output()?;
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(std::fs::read(output)?)
}

#[test]
#[ignore = "requires Vulkan RT: dielectric chain direction and solid angle density"]
fn specular_chain_matches_snell_and_solid_angle_jacobian() -> Result<()> {
    check_transport_probe("tests/specular_chain_probe.slang", "specular-chain")
}

#[test]
#[ignore = "requires Vulkan RT: first-surface path splitting"]
fn primary_split_covers_both_lobes_and_preserves_energy() -> Result<()> {
    check_transport_probe("tests/primary_split_probe.slang", "primary-split")
}

fn check_transport_probe(source: &str, suffix: &str) -> Result<()> {
    let code = compile(source, suffix, 4, 1, false)?;
    let mut gpu = RayDispatch::new_instanced(
        None,
        winit::dpi::PhysicalSize::new(8, 6),
        true,
        TriangleScene {
            triangles: &[],
            storage: &[0; 16],
        },
        &[],
        RayProgram {
            raygen: &code,
            ..voxel_pt::program(false, false)
        },
        None,
        size_of::<voxel_pt::Params>(),
        RayOutput::Hdr(None),
    )?;
    voxel_pt::initialize_tables(&mut gpu)?;
    gpu.set_shared_atlas(1, 1, &[255; 4])?;
    let params: voxel_pt::Params = bytemuck::Zeroable::zeroed();
    gpu.submit(bytemuck::bytes_of(&params))?;
    let image = gpu.read_hdr()?;
    gpu.close()?;
    for (index, pixel) in image.as_chunks::<16>().0.iter().enumerate() {
        let errors: [f32; 4] = bytemuck::pod_read_unaligned(pixel);
        assert!(
            errors.iter().all(|e| e.abs() < 1e-5),
            "pixel={index}, errors={errors:?}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires Vulkan RT: actual environment miss, solar MIS and blocked shadow"]
fn environment_miss_preserves_sky_sun_and_visibility() -> Result<()> {
    for (channels, strategy) in (3..=9).map(|n| (n, 1)).chain([(3, 2), (6, 2), (9, 2)]) {
        check_environment_packet(channels, strategy)?;
    }
    Ok(())
}

fn check_environment_packet(channels: u32, strategy: u32) -> Result<()> {
    let code = compile(
        "tests/environment_miss_probe.slang",
        &format!("environment-miss-{channels}-{strategy}"),
        channels,
        strategy,
        true,
    )?;
    // z=1 平面只遮挡 probe 的第五种阴影；其余射线均位于 z=0。
    let triangles = [
        [[-4., -4., 1., 0.], [-4., 4., 1., 0.], [4., 4., 1., 0.]],
        [[-4., -4., 1., 0.], [4., 4., 1., 0.], [4., -4., 1., 0.]],
    ];
    let mut gpu = RayDispatch::new_instanced(
        None,
        winit::dpi::PhysicalSize::new(192, 4),
        true,
        TriangleScene {
            triangles: &triangles,
            storage: &[0; 16],
        },
        &[TriangleInstance {
            triangles: 0..2,
            transform: [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0.],
        }],
        RayProgram {
            raygen: &code,
            miss: &code,
            closest_hit: &code,
            debug_info: false,
            ..voxel_pt::program(false, false)
        },
        None,
        size_of::<voxel_pt::Params>(),
        RayOutput::Hdr(None),
    )?;
    voxel_pt::initialize_tables(&mut gpu)?;
    gpu.set_shared_atlas(1, 1, &[255; 4])?;
    let mut p: voxel_pt::Params = bytemuck::Zeroable::zeroed();
    p.sun = [0., 1., 0.];
    p.sample_group = 256;
    let mut max_relative = 0.0_f32;
    let mut max_wavelength_delta = 0.0_f32;
    for native in [false, true] {
        p.air = if native {
            voxel_pt::Air::earth(&mut gpu, 63., p.sun)?
        } else {
            voxel_pt::Air::simple(p.sun)
        };
        for frame in [0, 17, 255, 1024] {
            p.frame = frame;
            gpu.submit(bytemuck::bytes_of(&p))?;
            let image = gpu.read_hdr()?;
            for (index, pixel) in image.as_chunks::<16>().0.iter().enumerate() {
                let value: [f32; 4] = bytemuck::pod_read_unaligned(pixel);
                assert!(
                    value[0].is_finite()
                        && value[0] < 3e-5
                        && value[1] == 0.
                        && value[2].is_finite()
                        && value[2] <= 0.00025,
                    "channels={channels} strategy={strategy} native={native} frame={frame} pixel={index}: {value:?}"
                );
                max_relative = max_relative.max(value[0]);
                max_wavelength_delta = max_wavelength_delta.max(value[2]);
            }
        }
    }
    gpu.close()?;
    println!(
        "environment channels={channels} strategy={strategy}: relative_error={max_relative:.9}, wavelength_delta_nm={max_wavelength_delta:.9}"
    );
    Ok(())
}

#[test]
#[ignore = "requires Vulkan RT: all packet widths, sampling strategies and FP32 fog layout"]
fn projected_fog_matches_inline_transport() -> Result<()> {
    for strategy in 0..5 {
        for channels in 3..=9 {
            if strategy == 2 && channels % 3 != 0 {
                continue;
            }
            let code = compile(
                "tests/fog_packet_probe.slang",
                &format!("fog-packet-{strategy}-{channels}"),
                channels,
                strategy,
                false,
            )?;
            let mut gpu = RayDispatch::new_instanced(
                None,
                winit::dpi::PhysicalSize::new(32, 8),
                true,
                TriangleScene {
                    triangles: &[],
                    storage: &[0; 16],
                },
                &[],
                RayProgram {
                    raygen: &code,
                    ..voxel_pt::program(false, false)
                },
                None,
                size_of::<voxel_pt::Params>(),
                RayOutput::Hdr(None),
            )?;
            voxel_pt::initialize_tables(&mut gpu)?;
            gpu.set_shared_atlas(1, 1, &[255; 4])?;
            let stride = (2 * channels).div_ceil(4) * 16;
            let mut p: voxel_pt::Params = bytemuck::Zeroable::zeroed();
            p.view_fog = gpu.replace_shader_resources(&vec![0; (stride * 32 * 8) as usize])?;
            p.view_fog_enabled = 1;
            p.sample_group = 256;
            for frame in [0, 17, 255] {
                p.frame = frame;
                gpu.submit(bytemuck::bytes_of(&p))?;
                let image = gpu.read_hdr()?;
                for pixel in image.as_chunks::<16>().0 {
                    let value: [f32; 4] = bytemuck::pod_read_unaligned(pixel);
                    assert!(
                        value[0].is_finite()
                            && value[0] < 3e-5
                            && value[1] == stride as f32
                            && value[2].is_finite()
                            && value[2] < 3e-5
                            && value[3] == 16.,
                        "strategy={strategy} channels={channels} frame={frame}: {value:?}"
                    );
                }
            }
            gpu.close()?;
        }
    }
    Ok(())
}
