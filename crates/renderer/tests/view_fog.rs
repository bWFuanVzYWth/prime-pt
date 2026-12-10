//! 生产物理源项与均匀薄层的解析输运比较；不依赖最终 PNG 或曝光。
use laser_engine::vulkan::{RayDispatch, RayOutput, RayProgram, TriangleScene};
use prime_renderer::Result;

#[test]
#[ignore = "requires Vulkan RT and runtime atmosphere initialization"]
fn opaque_roof_blocks_all_view_fog_inscattering() -> Result<()> {
    let atlas = mers::material_resources(bytemuck::cast_slice(&[1u32, 1, 0, 1, 1, 0]))?;
    let render = |roof| -> Result<Vec<f32>> {
        let mut positions = vec![[
            [-100., -100., 100.],
            [-100., 100., 100.],
            [100., 100., 100.],
            [100., -100., 100.],
        ]];
        if roof {
            positions.push([
                [-100., 1., -10.],
                [100., 1., -10.],
                [100., 1., 110.],
                [-100., 1., 110.],
            ]);
        }
        let count = positions.len();
        let mut attributes = vec![count as u32];
        attributes.extend(vec![0xffffff; count]);
        attributes.extend(vec![0.5f32.to_bits(); 8 * count]);
        let scene = prime_renderer::ReplayScene {
            world_y: Some(63.),
            sun: [0., 1., 0.],
            camera: [
                [0.; 4],
                [0., 0., 1., 0.],
                [0.005, 0., 0., 0.],
                [0., 0.005, 0., 0.],
            ],
            extent: [24, 16],
            atlas_size: [1, 1],
            atlas: vec![0, 0, 0, 255],
            regions: vec![prime_renderer::ReplayRegion {
                positions,
                attributes,
                emission: vec![0.; count],
                offset: [0.; 3],
            }],
        };
        // 黑色接收面隔离空气源项；有屋顶时，整段视线的向阳射线都命中不透明几何。
        let mut pt = prime_renderer::OffscreenPt::new(scene, &atlas, true)?;
        pt.render_frames(Default::default(), 32u32.try_into()?)?;
        let hdr = pt.read_hdr()?;
        pt.close()?;
        Ok(hdr
            .chunks_exact(16)
            .flat_map(|p| {
                p[..12]
                    .chunks_exact(4)
                    .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
            })
            .collect())
    };
    let open = render(false)?;
    assert!(open.iter().all(|v| v.is_finite()));
    assert!(
        open.iter().map(|v| f64::from(*v)).sum::<f64>() > 0.001,
        "open air must receive atmospheric inscattering"
    );
    let closed = render(true)?;
    assert!(
        closed.iter().all(|&v| v == 0.),
        "opaque roof leaked direct or multiple-scattering fog light"
    );
    Ok(())
}

#[test]
#[ignore = "requires Vulkan RT and runtime atmosphere initialization"]
fn pre_trace_publishes_current_frame_transport_before_main() -> Result<()> {
    // 消费探针只借用 Params 尾部；由宿主布局生成前缀，不能沿用历史 Air 的偏移。
    let prefix = std::mem::offset_of!(realtime_pt::Params, rr_jitter);
    assert_eq!(prefix % 16, 0);
    let out = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("view_fog_order.spv");
    let status =
        std::process::Command::new(std::env::var_os("SLANGC").unwrap_or_else(|| "slangc".into()))
            .args([
                "tests/view_fog_order.slang",
                "-target",
                "spirv",
                "-profile",
                "spirv_1_5",
                "-entry",
                "raygen_main",
                "-emit-spirv-directly",
                "-fvk-use-entrypoint-name",
                "-O3",
                "-I",
                atmosphere::SHADER_DIR,
                "-I",
                "../realtime_pt/shaders",
                "-I",
                laser_engine::openpbr::SHADER_DIR,
                "-o",
            ])
            .arg(&out)
            .arg(format!("-DFOG_PREFIX_BLOCKS={}", prefix / 16))
            .status()?;
    assert!(status.success());
    let code = std::fs::read(out)?;
    let constants = [prime_renderer::DecodeKey::BLOCK.constants()];
    // Fog 只读几何距离。近场接收面使空气中的透射率严格小于一，水下则发布恒等输运。
    let triangles = [
        [
            [-100., -100., 100., 0.],
            [-100., 100., 100., 0.],
            [100., 100., 100., 0.],
        ],
        [
            [-100., -100., 100., 0.],
            [100., 100., 100., 0.],
            [100., -100., 100., 0.],
        ],
    ];
    let mut gpu = RayDispatch::new_instanced_with_features(
        None,
        winit::dpi::PhysicalSize::new(1, 1),
        true,
        TriangleScene {
            triangles: &triangles,
            storage: &[0; 16],
        },
        &[laser_engine::vulkan::TriangleInstance {
            triangles: 0..2,
            transform: [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0.],
        }],
        size_of::<realtime_pt::Params>(),
        RayOutput::Hdr(None),
        Default::default(),
        realtime_pt::program(false, false).debug_info,
        |features| {
            let main = realtime_pt::program(features.opacity_micromap, features.shader_reorder);
            (
                RayProgram {
                    callables: &[],
                    raygen: &code,
                    debug_info: false,
                    ..main
                }
                .with_hit_constants(&constants)
                .with_pre_trace_pass(Some(realtime_pt::view_fog(
                    features.opacity_micromap,
                    false,
                    false,
                ))),
                None,
            )
        },
    )?;
    realtime_pt::initialize_tables(&mut gpu)?;
    gpu.set_shared_atlas(1, 1, &[255; 4])?;
    let mut p: realtime_pt::Params = bytemuck::Zeroable::zeroed();
    p.camera = [
        [0.; 4],
        [0., 0., 1., 0.],
        [0.1, 0., 0., 0.],
        [0., 0.1, 0., 0.],
    ];
    p.sun = [0., 1., 0.];
    p.air = realtime_pt::Air::earth(&mut gpu, 63., p.sun)?;
    p.view_fog = gpu.prepare_pre_trace_storage(realtime_pt::VIEW_FOG_BYTES_PER_PIXEL)?;
    p.view_fog_enabled = 1;
    p.sample_group = 256;
    for (frame, water) in [false, true, false, true].into_iter().enumerate() {
        p.frame = frame as u32;
        p.camera[0][3] = f32::from(water);
        gpu.submit(bytemuck::bytes_of(&p))?;
        let pixel: [f32; 4] = bytemuck::pod_read_unaligned(&gpu.read_hdr()?);
        assert_eq!(
            pixel,
            [f32::from(!water), 0., 0., 1.],
            "main must read this frame's result rather than uninitialized or previous-frame storage"
        );
    }
    gpu.close()?;
    Ok(())
}

#[test]
#[ignore = "requires Vulkan RT and runtime atmosphere initialization"]
fn view_transport_preserves_multiple_scattering_and_avoids_sky_double_count() -> Result<()> {
    let out = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("view_fog_probe.spv");
    let status =
        std::process::Command::new(std::env::var_os("SLANGC").unwrap_or_else(|| "slangc".into()))
            .args([
                "tests/view_fog_probe.slang",
                "-target",
                "spirv",
                "-profile",
                "spirv_1_5",
                "-emit-spirv-directly",
                "-fvk-use-entrypoint-name",
                "-O3",
                "-I",
                atmosphere::SHADER_DIR,
                "-I",
                laser_engine::shader_math::SHADER_DIR,
                "-o",
            ])
            .arg(&out)
            .status()?;
    assert!(status.success());
    let code = std::fs::read(out)?;
    let mut gpu = RayDispatch::new_instanced(
        None,
        winit::dpi::PhysicalSize::new(25, 1),
        true,
        TriangleScene {
            triangles: &[],
            storage: &[0; 16],
        },
        &[],
        RayProgram {
            callables: &[],
            raygen: &code,
            miss: &code,
            closest_hit: &code,
            specialization: &[],
            debug_info: false,
        },
        None,
        16,
        RayOutput::Hdr(None),
    )?;
    gpu.sky_view_spectrum(0.5, std::f32::consts::FRAC_PI_2)?;
    let scratch = gpu.replace_shader_resources(&[0; 4096])?;
    let mut params = [0u8; 16];
    params[..8].copy_from_slice(&scratch.to_le_bytes());
    gpu.submit(&params)?;
    let image = gpu.read_hdr()?;
    let values: Vec<[f32; 4]> = image
        .chunks_exact(16)
        .map(bytemuck::pod_read_unaligned)
        .collect();
    for group in 0..1 {
        let row = &values[group * 25..group * 25 + 25];
        for lane in 0..4 {
            let sigma = f64::from(row[0][lane]);
            let direct = f64::from(row[1][lane]);
            let indirect = f64::from(row[2][lane]);
            assert!(
                sigma > 0. && direct > 0. && indirect > 0.,
                "physical Earth source must contain direct and multiple scattering"
            );
            let integral = -(-sigma * 0.01).exp_m1() / sigma;
            for (mode, source) in [(3, direct + indirect), (4, 0.), (5, direct + indirect)] {
                let target = source * integral;
                let actual = f64::from(row[mode][lane]);
                assert!(
                    (actual - target).abs() <= target * 0.003 + 1e-9,
                    "group={group} lane={lane} mode={mode}: {actual} vs analytic {target}"
                );
            }
            assert_eq!(
                row[6][lane], 0.,
                "unoccluded sky already contains the atmospheric integral"
            );
            assert_eq!(
                row[4][lane], 0.,
                "blocked air must not receive clear-sky multiple scattering"
            );
            assert!((f64::from(row[7][lane]) - sigma * 0.01).abs() < 1e-6);
        }
        assert_eq!(
            row[8],
            [0.125, 0.25, 0.5, 1.],
            "FP32 record and sky bit must round-trip"
        );
        assert!(
            (row[9][0] - 20.).abs() < 0.002 && (row[9][1] - 25.).abs() < 0.002,
            "space ray must enter the atmosphere after 20 km: {:?}",
            row[9]
        );
        assert!(
            row[10][1] <= row[10][0],
            "a segment ending before atmospheric entry must remain empty"
        );
        for (i, scale) in [1_f64, 2e-8, 1e-12, 1e-24, 1e-36, 1e12]
            .into_iter()
            .enumerate()
        {
            for (half, base) in [[0.025, 0.05, 0.1, 0.2], [0.25, 0.5, 1., 2.]]
                .into_iter()
                .enumerate()
            {
                for lane in 0..4 {
                    let target = base[lane] * scale;
                    let actual = f64::from(row[11 + 2 * i + half][lane]);
                    assert!(
                        actual.is_finite() && (actual - target).abs() <= target * 2e-7,
                        "FP32 spectrum: scale={scale} lane={lane}: {actual} vs {target}"
                    );
                }
            }
        }
        for (lane, nm) in [670_f64, 720., 780., 830.].into_iter().enumerate() {
            let a = f64::from(atmosphere::SPECTRAL_WAVELENGTHS_NM[2]);
            let b = f64::from(atmosphere::SPECTRAL_WAVELENGTHS_NM[3]);
            let t = (nm / a).ln() / (b / a).ln();
            let target = 2e-8_f64 * 2_f64.powf(t);
            let actual = f64::from(row[23][lane]);
            assert!(
                actual.is_finite() && (actual - target).abs() < target * 0.01,
                "sunset tail must survive FP32 storage: {actual} vs {target}"
            );
        }
        assert!(row[24].iter().all(|v| v.is_finite()));
        assert!(
            row[24][0] >= 0. && row[24][0] < 1e-6,
            "zero endpoint must not create an unbounded logarithmic slope"
        );
        assert_eq!(row[24][1], 0.);
        assert_eq!(row[24][2], 0.);
        assert!((row[24][3] - 6e-8).abs() < 1e-12);
    }
    gpu.close()?;
    Ok(())
}
