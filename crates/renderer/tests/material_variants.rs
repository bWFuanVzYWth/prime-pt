use prime_renderer::{RayFeatures, Renderer, ReplayRegion, ReplayScene, Result, replay};
use std::{fs, path::Path};

const ATLAS: [[u8; 4]; 8] = [
    [151, 42, 28, 255],
    [28, 142, 51, 255],
    [31, 66, 175, 255],
    [178, 152, 42, 255],
    [84, 147, 133, 255],
    [149, 43, 123, 255],
    [94, 72, 167, 255],
    [244, 219, 198, 0],
];
const WIDTH: u32 = 112;
const HEIGHT: u32 = 16;
const TILED: u32 = 1 << 26;
const OVERLAY: u32 = 1 << 27;
const WHITE: u32 = 0xff_ffff;

fn fixed(texel: u32) -> [u32; 4] {
    [0, 2, texel, (1 << 16) | (texel + 1)]
}

fn scene(specialized: bool) -> ReplayScene {
    let overlay = |top: u32, base: u32| {
        let mut rule = vec![6, WHITE];
        rule.extend(fixed(top));
        rule.extend(fixed(base));
        rule
    };
    // 坐标零的 Java Random(0).nextInt(2) 选第二项。multipart 用 nextLong()
    // 重播种后选第一项。两条路径共享同一对候选纹素。
    let mut weighted = vec![1, 2, 1, 6, 2, 10];
    weighted.extend(fixed(5));
    weighted.extend(fixed(3));
    let mut multipart = vec![2];
    multipart.extend(&weighted);
    // 两层 multipart 直接通向任意 UV 叶，坐标原点与采样边界均在纹素 6。
    let mut multipart_leaf = vec![2, 2, 0, 0, 6, 0, 6, 0];
    multipart_leaf.extend([0.5f32.to_bits(); 8]);
    let stripes = [
        (0, 0, Vec::new()),
        (1, TILED, fixed(1).to_vec()),
        (2, TILED | OVERLAY, overlay(2, 0)),
        (3, TILED, weighted),
        (4, TILED | OVERLAY, overlay(7, 4)),
        (5, TILED, multipart),
        (6, TILED, multipart_leaf),
    ];
    let mut positions = Vec::new();
    let mut attributes = vec![stripes.len() as u32];
    let mut uv = Vec::new();
    let mut rules = Vec::new();
    for (i, (texel, flags, rule)) in stripes.into_iter().enumerate() {
        let x = i as f32 - 3.5;
        positions.push([
            [x, 0., -0.5],
            [x + 1., 0., -0.5],
            [x + 1., 0., 0.5],
            [x, 0., 0.5],
        ]);
        let flags = if specialized { flags } else { 0 };
        attributes.push(flags | WHITE | (1 << 24));
        if flags & TILED != 0 {
            uv.extend([rules.len() as u32, 1, 1, 0, 2, 0, 0, 0]);
            rules.extend(rule);
        } else {
            let u = (texel as f32 + 0.5) / ATLAS.len() as f32;
            for _ in 0..4 {
                uv.extend([u.to_bits(), 0.5f32.to_bits()]);
            }
        }
    }
    attributes.extend(uv);
    attributes.extend(rules);
    ReplayScene {
        sun: [0., 1., 0.],
        camera: [
            [0., 1., 0., 0.],
            [0., -1., 0., 0.],
            [3.5, 0., 0., 0.],
            [0., 0., 0.5, 0.],
        ],
        extent: [WIDTH, HEIGHT],
        atlas_size: [ATLAS.len() as u32, 1],
        atlas: ATLAS.concat(),
        regions: vec![ReplayRegion {
            positions,
            attributes,
            offset: [0.; 3],
            emission: Vec::new(),
        }],
    }
}

#[test]
#[ignore = "requires Vulkan ray tracing"]
fn specialized_materials_match_explicit_uv() -> Result<()> {
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("material-variants");
    let specialized = out.join("specialized");
    let reference = out.join("reference");
    for (mode, file) in [
        (Renderer::VanillaRt, "first-hit.png"),
        (Renderer::RealtimePt, "path-trace.png"),
    ] {
        replay(
            mode,
            scene(false),
            WIDTH,
            true,
            &reference,
            RayFeatures::default(),
        )?;
        let expected_image = fs::read(reference.join(file))?;
        for omm in [false, true] {
            for ser in [false, true] {
                let features = RayFeatures {
                    opacity_micromap: omm,
                    shader_reorder: ser,
                };
                replay(mode, scene(true), WIDTH, true, &specialized, features)?;
                assert!(
                    fs::read(specialized.join(file))? == expected_image,
                    "{file} differs from explicit UV with OMM={omm} SER={ser}"
                );
            }
        }
        if mode == Renderer::VanillaRt {
            // 额外逐条验证原始颜色，防止两次渲染都未命中场景而误通过。
            let pixels: Vec<_> = (0..WIDTH * HEIGHT)
                .flat_map(|i| ATLAS[(i % WIDTH / 16) as usize])
                .collect();
            let expected = out.join("colors.png");
            laser_engine::capture::write_png(&expected, WIDTH as usize, HEIGHT as usize, &pixels)?;
            assert!(
                expected_image == fs::read(expected)?,
                "unexpected stripe colors"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires Vulkan ray tracing"]
fn stochastic_rectangle_bounds_match_texture_lookup() -> Result<()> {
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stochastic-rectangle");
    let glass = |mapping| {
        let mut s = scene(true);
        let r = &mut s.regions[0];
        r.positions = vec![r.positions[3]];
        r.attributes = vec![
            1,
            TILED | (1 << 28) | WHITE,
            0,
            1,
            1,
            0,
            2,
            0,
            0,
            0,
            0,
            mapping,
            0,
            (1 << 16) | 2,
        ];
        s.camera[2][0] = 0.5;
        s.extent = [128, 128];
        s.atlas_size = [2, 1];
        s.atlas = vec![150, 80, 30, 102, 30, 70, 150, 163];
        s
    };
    let features = RayFeatures {
        opacity_micromap: true,
        shader_reorder: true,
    };
    replay(Renderer::RealtimePt, glass(2), 128, true, &out, features)?;
    let image = out.join("path-trace.png");
    let reference = fs::read(&image)?;
    // 故意提供另一张图集的窄界，验证回放用当前图集刷新后逐像素等同完整采样。
    replay(
        Renderer::RealtimePt,
        glass(2 | (200 << 8) | (55 << 16)),
        128,
        true,
        &out,
        features,
    )?;
    assert!(fs::read(image)? == reference);
    Ok(())
}
