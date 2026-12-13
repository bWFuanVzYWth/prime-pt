#![cfg(feature = "vcm")]

use prime_renderer::{
    OffscreenPt, ReplayRegion, ReplayScene, Result, SequenceOptions, VcmDiagnostics,
};
use std::num::NonZeroU32;

fn floor(x0: f32, x1: f32, y: f32) -> [[f32; 3]; 4] {
    [[x0, y, -1.], [x0, y, 1.], [x1, y, 1.], [x1, y, -1.]]
}

// 相机只看黑色遮阳板下的左半面。右侧亮面距采样点约 22 mm，落在 40 mm 的合并半径内。
// 同平面允许跨面片，降低右半面后不能把光子从另一层带回阴影。
fn merges(receiver: [[f32; 3]; 4]) -> Result<f32> {
    let atlas = mers::material_resources(bytemuck::cast_slice(&[1u32, 1, 0, 1, 1, 0]))?;
    let mut attributes = vec![3, 0xffffff, 0xffffff, 0];
    attributes.extend([0.5f32.to_bits(); 24]);
    let scene = ReplayScene {
        world_y: None,
        sun: [0., 1., 0.],
        camera: [
            [-0.012, 1., 0., 0.],
            [0., -1., 0., 0.],
            [0.003, 0., 0., 0.],
            [0., 0., 0.32, 0.],
        ],
        extent: [8, 16],
        atlas_size: [1, 1],
        atlas: vec![255; 4],
        regions: vec![ReplayRegion {
            positions: vec![floor(-1., 0., 0.), receiver, floor(-1., 0.01, 1.1)],
            attributes,
            emission: vec![],
            offset: [0.; 3],
        }],
    };
    let mut pt = OffscreenPt::new_vcm(
        scene,
        &atlas,
        true,
        16384,
        0,
        VcmDiagnostics {
            counts: true,
            caustics: false,
        },
    )?;
    pt.render_frames(SequenceOptions::default(), NonZeroU32::new(1).unwrap())?;
    let image = pt.read_hdr()?;
    pt.close()?;
    Ok(image
        .chunks_exact(16)
        .map(|p| f32::from_ne_bytes(p[..4].try_into().unwrap()))
        .sum())
}

#[test]
#[ignore = "requires Vulkan ray tracing"]
fn photon_merging_distinguishes_coplanar_faces_from_thin_steps() -> Result<()> {
    let same = merges(floor(0., 1., 0.))?;
    let far = merges(floor(0., 1., -0.01))?;
    let near = merges(floor(0., 1., -0.002))?;
    // 在 x=0 处连续折下，亮面的光子同样有毫米级高度差。
    let mut slope = floor(0., 1., 0.);
    slope[2][1] = -0.1;
    slope[3][1] = -0.1;
    let bent = merges(slope)?;
    eprintln!("VCM solar merges: coplanar={same}, 10mm={far}, 2mm={near}, slope={bent}");
    assert!(same > 0., "no photons crossed the coplanar seam");
    assert!(bent > 0., "no photons crossed the shallow bend");
    assert_eq!(far, 0., "control receiver is not fully shaded");
    assert_eq!(near, 0., "photons leaked across a 2 mm step");
    Ok(())
}
