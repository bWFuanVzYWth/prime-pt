use laser_engine::vulkan::{RayDispatch, RayOutput, RayProgram, TriangleScene};
use prime_renderer::{OffscreenPt, ReplayRegion, ReplayScene, Result};
use std::num::NonZeroU32;

#[test]
#[ignore = "requires Vulkan ray tracing and spectral atmosphere"]
fn deep_night_without_fog_does_not_amplify_spectral_tails() -> Result<()> {
    let atlas = mers::material_resources(bytemuck::cast_slice(&[1u32, 1, 0, 1, 1, 0]))?;
    for elevation in [-30_f32, -45., -60., -75., -90.] {
        let angle = elevation.to_radians();
        let scene = ReplayScene {
            world_y: Some(41.),
            sun: [angle.cos(), angle.sin(), 0.],
            camera: [
                [0.; 4],
                [0., 0., 1., 0.],
                [3., 0., 0., 0.],
                [0., 3., 0., 0.],
            ],
            extent: [64, 32],
            atlas_size: [1, 1],
            atlas: vec![255; 4],
            regions: vec![],
        };
        let mut pt = OffscreenPt::new(scene, &atlas, true)?;
        pt.set_view_fog(false);
        pt.render_frames(Default::default(), 16u32.try_into()?)?;
        let hdr = pt.read_hdr()?;
        pt.close()?;
        let mut peak = 0_f32;
        for p in hdr.as_chunks::<16>().0 {
            for c in p[..12].as_chunks::<4>().0 {
                let v = f32::from_le_bytes(*c);
                assert!(
                    v.is_finite(),
                    "night elevation={elevation} nonfinite channel"
                );
                peak = peak.max(v.abs());
            }
        }
        eprintln!("night elevation={elevation} peak={peak}");
        if peak > 1e-4 {
            let mut probe = sky_probe()?;
            let (_, _, addresses) = probe.sky_view_spectrum(0.478, angle)?;
            for row in [0, 64, 128, 192, 255] {
                for column in [0, 128, 255] {
                    let low = probe_pixel(&mut probe, addresses[0], row, column)?;
                    let high = probe_pixel(&mut probe, addresses[1], row, column)?;
                    eprintln!("raw ({column},{row}) {low:?} {high:?}");
                }
            }
            probe.close()?;
        }
        assert!(
            peak < 1e-4,
            "night elevation={elevation} spectrum amplified to {peak}"
        );
    }
    Ok(())
}

fn sky_probe() -> Result<RayDispatch> {
    let out = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("sky_spectrum.spv");
    let status =
        std::process::Command::new(std::env::var_os("SLANGC").unwrap_or_else(|| "slangc".into()))
            .args([
                "tests/sky_spectrum.slang",
                "-target",
                "spirv",
                "-profile",
                "spirv_1_5",
                "-emit-spirv-directly",
                "-fvk-use-entrypoint-name",
                "-O3",
                "-o",
            ])
            .arg(&out)
            .status()?;
    assert!(status.success());
    let code = std::fs::read(out)?;
    Ok(RayDispatch::new_instanced(
        None,
        winit::dpi::PhysicalSize::new(1, 1),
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
    )?)
}
fn probe_pixel(
    dispatch: &mut RayDispatch,
    address: u64,
    row: u32,
    column: u32,
) -> Result<[f32; 4]> {
    let mut args = address.to_le_bytes().to_vec();
    args.extend(row.to_le_bytes());
    args.extend(column.to_le_bytes());
    dispatch.submit(&args)?;
    let bytes = dispatch.read_hdr()?;
    Ok(std::array::from_fn(|k| {
        f32::from_le_bytes(bytes[4 * k..4 * k + 4].try_into().unwrap())
    }))
}

#[test]
#[ignore = "requires Vulkan RT: native atmosphere spectrum versus independent 1nm CIE quadrature"]
fn native_sky_spectrum_matches_cie_integration() -> Result<()> {
    let elevation = 35_f32.to_radians();
    let mut dispatch = sky_probe()?;
    let (_, _, pixels) = dispatch.sky_view_spectrum(0.2, elevation)?;
    assert_ne!(
        pixels[0], pixels[1],
        "spectral groups must own distinct outputs"
    );
    assert_eq!(dispatch.sky_view_spectrum(0.2, elevation)?.2, pixels);
    let low = probe_pixel(&mut dispatch, pixels[0], 159, 51)?.map(f32::exp);
    let high = probe_pixel(&mut dispatch, pixels[1], 159, 51)?.map(f32::exp);
    let spectrum: [f32; 8] = std::array::from_fn(|i| if i < 4 { low[i] } else { high[i - 4] });
    dispatch.close()?;
    let (model, mapping) = atmosphere::Parameters::sky_view(0.2, elevation);
    let rgb = model.solar_irradiance_rgb();
    let scale = 8. / (0.2627002 * rgb[0] + 0.67799807 * rgb[1] + 0.059301715 * rgb[2]);
    let source: [[f32; 4]; 2] = std::array::from_fn(|g| {
        atmosphere::Parameters::spectral_group(g)
            .unwrap()
            .solar_irradiance()
    });
    let transfer: [f64; 8] =
        std::array::from_fn(|k| f64::from(spectrum[k]) / f64::from(source[k / 4][k % 4]));
    let nodes = atmosphere::SPECTRAL_WAVELENGTHS_NM.map(f64::from);
    let mut xyz = [0.; 3];
    for nm in 360..=830 {
        let wavelength = f64::from(nm);
        let i = nodes
            .partition_point(|v| *v <= wavelength)
            .saturating_sub(1)
            .min(6);
        let t = (wavelength / nodes[i]).ln() / (nodes[i + 1] / nodes[i]).ln();
        // 独立重建传输，再乘完整D65源谱；不复用GPU重建或旧Bradford矩阵。
        let power = (transfer[i].ln() * (1. - t) + transfer[i + 1].ln() * t).exp()
            * f64::from(laser_engine::color::rgb_spectrum::d65_normalized(nm as f32))
            * f64::from(atmosphere::SOLAR_D65_SCALE);
        let cmf = laser_engine::color::spectrum::cie_sample(wavelength);
        let quadrature = if nm == 360 || nm == 830 { 0.5 } else { 1. };
        for c in 0..3 {
            xyz[c] += power * cmf[c] * quadrature * f64::from(scale);
        }
    }
    let expected = laser_engine::color::spectrum::xyz_to_linear_srgb(xyz);
    let e = mapping[12 + 159][1];
    let cp = 1. - 2. * (51. / 255_f32).powi(4);
    let dir = glam::Vec3::new(e.cos() * (1. - cp * cp).sqrt(), e.sin(), e.cos() * cp);
    let right = dir.cross(glam::Vec3::Y).normalize();
    let up = right.cross(dir);
    let scene = ReplayScene {
        world_y: Some(-237.),
        sun: [0., elevation.sin(), elevation.cos()],
        camera: [
            [0.; 4],
            dir.extend(0.).to_array(),
            (right * 1e-6).extend(0.).to_array(),
            (up * 1e-6).extend(0.).to_array(),
        ],
        extent: [8, 8],
        atlas_size: [1, 1],
        atlas: vec![255; 4],
        regions: vec![],
    };
    let atlas = mers::material_resources(bytemuck::cast_slice(&[1u32, 1, 0, 1, 1, 0]))?;
    let mut session = OffscreenPt::new(scene, &atlas, true)?;
    session.render_frames(Default::default(), NonZeroU32::new(4096).unwrap())?;
    let image = session.read_hdr()?;
    session.close()?;
    let mut actual = [0_f64; 3];
    for pixel in image.as_chunks::<16>().0 {
        for c in 0..3 {
            actual[c] += f64::from(f32::from_le_bytes(pixel[4 * c..4 * c + 4].try_into()?)) / 64.;
        }
    }
    for c in 0..3 {
        assert!(
            (actual[c] / expected[c] - 1.).abs() < 0.003,
            "channel={c}: native spectral integral {} != {}",
            actual[c],
            expected[c]
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires Vulkan RT: D65 source, common sensor white point and atmospheric reddening"]
fn space_sun_is_neutral_and_low_sun_stays_warm() -> Result<()> {
    let atlas = mers::material_resources(bytemuck::cast_slice(&[1u32, 1, 0, 1, 1, 0]))?;
    let render_sun = |world_y: f32, elevation: f32| -> Result<[f64; 3]> {
        let direction = glam::Vec3::new(0., elevation.sin(), elevation.cos());
        let right = direction.cross(glam::Vec3::Y).normalize();
        let up = right.cross(direction);
        let scene = ReplayScene {
            world_y: Some(world_y),
            sun: direction.to_array(),
            camera: [
                [0.; 4],
                direction.extend(0.).to_array(),
                (right * 1e-6).extend(0.).to_array(),
                (up * 1e-6).extend(0.).to_array(),
            ],
            extent: [8, 8],
            atlas_size: [1, 1],
            atlas: vec![255; 4],
            regions: vec![],
        };
        let mut session = OffscreenPt::new(scene, &atlas, true)?;
        session.render_frames(Default::default(), NonZeroU32::new(4096).unwrap())?;
        let image = session.read_hdr()?;
        session.close()?;
        let mut rgb = [0.; 3];
        for pixel in image.as_chunks::<16>().0 {
            for k in 0..3 {
                rgb[k] += f64::from(f32::from_le_bytes(pixel[4 * k..4 * k + 4].try_into()?)) / 64.;
            }
        }
        Ok(rgb)
    };
    let space = render_sun(399_563., 35_f32.to_radians())?;
    let y = space[0] * 0.212639 + space[1] * 0.715169 + space[2] * 0.072192;
    let normalized = space.map(|v| v / y);
    eprintln!("space sun RGB/Y={normalized:?}");
    assert!(normalized.iter().all(|v| (v - 1.).abs() < 0.003));
    let low = render_sun(63., 5_f32.to_radians())?;
    eprintln!("low sun RGB={low:?}");
    assert!(low[0] > low[1] * 1.1 && low[0] > low[2] * 1.3);
    Ok(())
}

// 黑墙隔离表面贡献；增减顶盖均不应在眼睛与墙之间产生空气散射。
fn air_radiance(covered: bool, sun: [f32; 3], fog: bool) -> Result<f32> {
    let atlas = mers::material_resources(bytemuck::cast_slice(&[1u32, 1, 0, 1, 1, 0]))?;
    let mut positions = vec![[
        [-10., -10., 128.],
        [10., -10., 128.],
        [10., 10., 128.],
        [-10., 10., 128.],
    ]];
    if covered {
        positions.push([
            [-500., 3., -500.],
            [-500., 3., 500.],
            [500., 3., 500.],
            [500., 3., -500.],
        ]);
    }
    let n = positions.len();
    let mut attributes = vec![n as u32];
    attributes.resize(1 + n, 0);
    attributes.resize(1 + 9 * n, 0.5f32.to_bits());
    let scene = ReplayScene {
        world_y: Some(63.),
        sun,
        camera: [
            [0.; 4],
            [0., 0., 1., 0.],
            [0.01, 0., 0., 0.],
            [0., 0.01, 0., 0.],
        ],
        extent: [16, 16],
        atlas_size: [1, 1],
        atlas: vec![0, 0, 0, 255],
        regions: vec![ReplayRegion {
            positions,
            attributes,
            offset: [0.; 3],
            emission: vec![],
        }],
    };
    let mut session = OffscreenPt::new(scene, &atlas, true)?;
    session.set_view_fog(fog);
    session.render_frames(Default::default(), NonZeroU32::new(32).unwrap())?;
    let hdr = session.read_hdr()?;
    session.close()?;
    let mut total = 0.;
    for pixel in hdr.chunks_exact(16) {
        for c in pixel[..12].chunks_exact(4) {
            let radiance = f32::from_le_bytes(c.try_into()?);
            assert!(radiance.is_finite());
            total += radiance;
        }
    }
    Ok(total / (3. * 256.))
}

#[test]
#[ignore = "requires Vulkan ray tracing"]
fn view_fog_adds_only_visible_air_light_and_can_be_disabled() -> Result<()> {
    let sun = [0., 0.6, 0.8];
    let lit = air_radiance(false, sun, true)?;
    let covered = air_radiance(true, sun, true)?;
    let night = air_radiance(false, [0., -1., 0.], true)?;
    let disabled = air_radiance(false, sun, false)?;
    eprintln!("Air HDR mean: clear={lit}, shaded={covered}, night={night}");
    assert!(
        lit > 1e-5,
        "visible air must scatter when view fog is enabled"
    );
    assert!([covered, night, disabled].iter().all(|x| x.abs() < 1e-7));
    Ok(())
}

// 同一张 HDR 图同时覆盖圆心、盘边和盘外。离开边界一个像素以上时，抖动不影响归类。
#[test]
#[ignore = "requires Vulkan ray tracing"]
fn uniform_solar_disk_preserves_projected_irradiance() -> Result<()> {
    let atlas = mers::material_resources(bytemuck::cast_slice(&[1u32, 1, 0, 1, 1, 0]))?;
    let angle = atmosphere::Parameters::earth().sun_angular_radius();
    let extent = 128usize;
    let half_width = 2. * angle.tan();
    let scene = ReplayScene {
        world_y: None,
        sun: [0., 1., 0.],
        camera: [
            [0.; 4],
            [0., 1., 0., 0.],
            [half_width, 0., 0., 0.],
            [0., 0., half_width, 0.],
        ],
        extent: [extent as u32; 2],
        atlas_size: [1, 1],
        atlas: vec![255; 4],
        regions: vec![],
    };
    let render = |capture| -> Result<Vec<u8>> {
        let mut session = OffscreenPt::new(capture, &atlas, true)?;
        session.render_frames(Default::default(), NonZeroU32::new(16).unwrap())?;
        let hdr = session.read_hdr()?;
        session.close()?;
        Ok(hdr)
    };
    let background_scene = ReplayScene {
        world_y: None,
        sun: [0., 0.6, 0.8],
        camera: scene.camera,
        extent: scene.extent,
        atlas_size: [1, 1],
        atlas: vec![255; 4],
        regions: vec![],
    };
    let hdr = render(scene)?;
    let background = render(background_scene)?;
    let dx = 2. * half_width / extent as f32;
    let mut irradiance = 0.;
    for (i, pixel) in hdr.chunks_exact(16).enumerate() {
        let x = (i % extent) as f32 + 0.5;
        let y = (i / extent) as f32 + 0.5;
        let r = (dx * x - half_width).hypot(dx * y - half_width);
        // 同一波长包的背景消去CIE蒙特卡洛色噪声；几何盘和投影立体角的断言保留。
        let luminance = |p: &[u8]| -> f32 {
            let rgb: [f32; 3] = std::array::from_fn(|k| {
                f32::from_le_bytes(p[4 * k..4 * k + 4].try_into().unwrap())
            });
            0.212639 * rgb[0] + 0.715169 * rgb[1] + 0.072192 * rgb[2]
        };
        let base = luminance(&background[16 * i..16 * i + 16]);
        let disk = (luminance(pixel) - base) / (base / 0.12);
        if r < angle.tan() - dx {
            assert!((disk * angle.sin().powi(2) - 1.).abs() < 1e-4);
        } else if r > angle.tan() + dx {
            assert!(disk.abs() < 1e-5);
        }
        // 针孔像平面的立体角雅可比再乘入射余弦。
        irradiance += disk * dx * dx / (1. + r * r).powi(2);
    }
    let relative = irradiance / std::f32::consts::PI - 1.;
    eprintln!("solar disk projected irradiance relative error: {relative}");
    assert!(relative.abs() < 0.005);
    Ok(())
}

// simple_engine/crates/atmosphere/tests/reference.json，原始 RTX 4090 参考的太阳侧三个方向。
// 35° 在旧的 25° 和 40° 烘焙层之间，0.2 km 也位于旧的高度范围外。
#[test]
#[ignore = "requires Vulkan ray tracing"]
fn circumsolar_radiance_matches_original_skyview() -> Result<()> {
    let elevation = 35_f32.to_radians();
    let mut dispatch = sky_probe()?;
    for (x, reference) in [
        (25., [4.1954818_f32, 4.241456, 4.2625566]),
        (51., [3.2851408, 3.3743172, 3.5350893]),
        (76., [2.8770196, 3.0125203, 3.268138]),
    ] {
        let (_, _, pixels) = dispatch.sky_view(0.2, elevation)?;
        let actual = probe_pixel(&mut dispatch, pixels, 159, x as u32)?;
        let actual = actual.map(f32::exp);
        let errors =
            std::array::from_fn::<_, 3, _>(|i| (actual[i] / reference[i].exp() - 1.).abs());
        eprintln!("sky ({x},159) relative RGB error {errors:?}");
        assert!(errors.iter().all(|&v| v < 0.001));
    }
    dispatch.close()?;
    Ok(())
}
