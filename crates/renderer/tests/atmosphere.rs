use prime_renderer::{OffscreenPt, ReplayRegion, ReplayScene, Result};
use std::num::NonZeroU32;

// 黑色远墙隔离空气自身的辐亮度。顶盖只挡太阳，始终处于水平相机视锥之外。
fn air_radiance(covered: bool, sun: [f32; 3]) -> Result<f32> {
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
        atlas: vec![255; 4],
        regions: vec![ReplayRegion {
            positions,
            attributes,
            offset: [0.; 3],
            emission: vec![],
        }],
    };
    let mut session = OffscreenPt::new(scene, &atlas, true)?;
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
fn terrain_shadows_reduce_scattering_in_front_of_a_black_wall() -> Result<()> {
    let sun = [0., 0.6, 0.8];
    let lit = air_radiance(false, sun)?;
    let covered = air_radiance(true, sun)?;
    let night = air_radiance(false, [0., -1., 0.])?;
    eprintln!("Air HDR mean: clear={lit}, shaded={covered}, night={night}");
    assert!(lit > 1e-4 && covered < 0.5 * lit && night.abs() < 1e-7);
    Ok(())
}

// simple_engine/crates/atmosphere/tests/reference.json，原始 RTX 4090 参考的太阳侧三个方向。
// 35° 在旧的 25° 和 40° 烘焙层之间，0.2 km 也位于旧的高度范围外。
#[test]
#[ignore = "requires Vulkan ray tracing"]
fn circumsolar_radiance_matches_original_skyview() -> Result<()> {
    let elevation = 35_f32.to_radians();
    let (s, c) = elevation.sin_cos();
    let sun = [0., s, c];
    let (model, mapping) = atmosphere::Parameters::sky_view(0.2, elevation);
    let e = mapping[12 + 159][1];
    let rgb = model.solar_irradiance_rgb();
    let scale = 8. / (0.2627002 * rgb[0] + 0.67799807 * rgb[1] + 0.059301715 * rgb[2]);
    let atlas = mers::material_resources(bytemuck::cast_slice(&[1u32, 1, 0, 1, 1, 0]))?;
    for (x, reference) in [
        (25., [4.1954818_f32, 4.241456, 4.2625566]),
        (51., [3.2851408, 3.3743172, 3.5350893]),
        (76., [2.8770196, 3.0125203, 3.268138]),
    ] {
        let cp = 1. - 2. * (x / 255_f32).powi(4);
        let sp = (1. - cp * cp).sqrt();
        let dir = glam::Vec3::new(e.cos() * sp, e.sin(), e.cos() * cp);
        let right = dir.cross(glam::Vec3::Y).normalize();
        let up = right.cross(dir);
        let scene = ReplayScene {
            world_y: Some(-237.),
            sun,
            camera: [
                [0.; 4],
                dir.extend(0.).to_array(),
                (right * 1e-6).extend(0.).to_array(),
                (up * 1e-6).extend(0.).to_array(),
            ],
            extent: [4, 4],
            atlas_size: [1, 1],
            atlas: vec![255; 4],
            regions: vec![],
        };
        let mut pt = OffscreenPt::new(scene, &atlas, true)?;
        pt.render_frames(Default::default(), NonZeroU32::new(1).unwrap())?;
        let image = pt.read_hdr()?;
        pt.close()?;
        let pixel = |k: usize| f32::from_le_bytes(image[4 * k..4 * k + 4].try_into().unwrap());
        let [r, g, b] = [pixel(0), pixel(1), pixel(2)];
        let actual = [
            0.627404 * r + 0.329283 * g + 0.043313 * b,
            0.069097 * r + 0.919540 * g + 0.011362 * b,
            0.016392 * r + 0.088013 * g + 0.895595 * b,
        ];
        let errors = std::array::from_fn::<_, 3, _>(|i| {
            (actual[i] / (scale * reference[i].exp()) - 1.).abs()
        });
        eprintln!("sky ({x},159) relative RGB error {errors:?}");
        assert!(errors.iter().all(|&v| v < 0.001));
    }
    Ok(())
}
