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
