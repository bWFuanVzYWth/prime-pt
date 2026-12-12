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
        world_y: None,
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
fn reachable_material_union_matches_the_selected_texel() -> Result<()> {
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("mers-material-capabilities");
    // 随机模型和遮挡贴层跨过漫反射、MERS 介质和分数金属的边界。
    // 显式 UV 只注册选中的纹素，两种 SBT 划分必须产生相同的路径。
    let ids = [
        "unknown",
        "stone",
        "gold_block",
        "granite",
        "glass",
        "iron_block",
        "oak_log",
        "red_wool",
    ];
    let mut packet: Vec<_> = [8u32, 1, 8]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    for (x, name) in ids.iter().enumerate() {
        let id = format!("minecraft:block/{name}");
        packet.extend(
            [x as u32, 0, 1, 1, id.len() as u32]
                .into_iter()
                .flat_map(u32::to_le_bytes),
        );
        packet.extend(id.bytes());
    }
    packet.extend([1u32, 1, 0].into_iter().flat_map(u32::to_le_bytes));
    let atlas = mers::material_resources(&packet)?;
    let render = |tiled, glass_alpha| -> Result<Vec<u8>> {
        let mut scene = scene(tiled);
        scene.atlas[4 * 4 + 3] = glass_alpha;
        prime_renderer::replay_with_presets(
            Renderer::RealtimePt,
            scene,
            WIDTH,
            true,
            &out,
            RayFeatures {
                opacity_micromap: true,
                shader_reorder: true,
            },
            Some(&atlas),
            [0; 2],
        )?;
        Ok(fs::read(out.join("path-trace.png"))?)
    };
    for alpha in [255, 0] {
        // 混合段中，透过镂空贴层命中玻璃时，其自身 alpha 为零也须保留界面。
        assert!(
            render(false, alpha)? == render(true, alpha)?,
            "material specialization changed the selected texel's response with glass alpha {alpha}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires Vulkan ray tracing"]
fn normal_mapping_follows_the_visible_uv_leaf() -> Result<()> {
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("normal-uv-leaf");
    let id = b"minecraft:block/lava_still";
    let mut packet: Vec<_> = [32u32, 16, 2]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    for x in [0u32, 16] {
        packet.extend(
            [x, 0, 16, 16, id.len() as u32]
                .into_iter()
                .flat_map(u32::to_le_bytes),
        );
        packet.extend(id);
    }
    packet.extend([1u32, 1, 0].into_iter().flat_map(u32::to_le_bytes));
    let atlas = mers::material_resources(&packet)?;
    assert_ne!(
        atlas.block_features([0, 0], [31, 15]) & voxel_material::features::NORMAL,
        0
    );

    let render = |layered: bool, visible: bool| -> Result<Vec<u8>> {
        let mut s = scene(true);
        s.camera[2][0] = 0.5;
        s.extent = [64, 64];
        s.sun = [0.6, 0.8, 0.];
        s.atlas_size = [32, 16];
        s.atlas = (0..32 * 16)
            .flat_map(|p| [170, 170, 170, if p % 32 < 16 || visible { 255 } else { 0 }])
            .collect();
        let region = &mut s.regions[0];
        region.positions = vec![region.positions[3]];
        let base = [0, 2, 0, (16 << 16) | 16];
        let top = [0, 6, 32, (16 << 16) | 16];
        region.attributes = vec![1, TILED | WHITE, 0, 1, 1, 0, 2, 0, 0, 0];
        if layered {
            region.attributes[1] |= OVERLAY;
            // 两层使用不同的坐标轴。顶层取加权规则在原点选中的第二个叶。
            region.attributes.extend([16, WHITE, 1, 2, 1, 6, 2, 10]);
            region.attributes.extend(base);
            region.attributes.extend(top);
            region.attributes.extend(base);
        } else {
            region.attributes.extend(if visible { top } else { base });
        }
        prime_renderer::replay_with_presets(
            Renderer::RealtimePt,
            s,
            64,
            true,
            &out,
            RayFeatures::default(),
            Some(&atlas),
            [1, 0],
        )?;
        Ok(fs::read(out.join("path-trace.png"))?)
    };
    let base = render(false, false)?;
    let top = render(false, true)?;
    assert!(
        base != top,
        "the rotated normal map must change the reference"
    );
    assert!(render(true, false)? == base);
    assert!(render(true, true)? == top);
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
    for (mode, file) in [
        (Renderer::RealtimePt, "path-trace.png"),
        (Renderer::VanillaRt, "first-hit.png"),
    ] {
        let out = out.join("cutout");
        let render_cutout = |mapping| -> Result<Vec<u8>> {
            let mut scene = glass(mapping);
            scene.regions[0].attributes[1] = TILED | (1 << 24) | WHITE;
            replay(mode, scene, 128, true, &out, features)?;
            Ok(fs::read(out.join(file))?)
        };
        // 旧包络会把整段判为不透明，但当前图集的第一个纹素应被裁掉。
        assert!(render_cutout(2)? == render_cutout(2 | (255 << 8))?);
    }
    Ok(())
}

#[test]
#[ignore = "requires Vulkan ray tracing"]
fn mixed_sided_section_preserves_cutout_from_both_sides() -> Result<()> {
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("mixed-sided-section");
    let render = |above: bool, reference: bool, omm: bool| -> Result<Vec<u8>> {
        let mut s = scene(true);
        if !above {
            s.camera[0][1] = -1.;
            s.camera[1][1] = 1.;
        }
        let region = &mut s.regions[0];
        // 首个条带横跨实心和透明纹素，第二个是固定矩形，其余保持双面。
        // 顶点绕序使前两条带的正面朝下，对照场景显式移走背面条带。
        for index in 0..2 {
            if reference && above {
                for v in &mut region.positions[index] {
                    v[0] += 100.;
                }
            } else if !reference {
                region.attributes[1 + index] |= 1 << 25;
            }
        }
        let first_uv = 1 + region.positions.len();
        for (i, u) in [0.75f32, 1., 1., 0.75].into_iter().enumerate() {
            region.attributes[first_uv + 2 * i] = u.to_bits();
            region.attributes[first_uv + 2 * i + 1] = (if i < 2 { 0f32 } else { 1. }).to_bits();
        }
        replay(
            Renderer::VanillaRt,
            s,
            WIDTH,
            true,
            &out,
            RayFeatures {
                opacity_micromap: omm,
                shader_reorder: false,
            },
        )?;
        Ok(fs::read(out.join("first-hit.png"))?)
    };
    for above in [false, true] {
        let expected = render(above, true, false)?;
        for omm in [false, true] {
            assert!(
                render(above, false, omm)? == expected,
                "mixed section differs: above={above}, OMM={omm}"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires Vulkan ray tracing"]
fn reprojection_preserves_visible_history_and_resets_uncovered_pixels() -> Result<()> {
    use prime_renderer::{OffscreenPt, SequenceOptions};
    use std::num::NonZeroU32;
    let atlas = mers::material_resources(bytemuck::cast_slice(&[8u32, 1, 0, 1, 1, 0]))?;
    let mut session = OffscreenPt::new(scene(false), &atlas, true)?;
    let two = NonZeroU32::new(2).unwrap();
    let mut options = SequenceOptions::default();
    session.render_frames(options, two)?;
    let ordinary = session.read_hdr()?;
    options.reproject = true;
    session.render_frames(options, two)?;
    for (a, b) in session
        .read_hdr()?
        .chunks_exact(16)
        .zip(ordinary.chunks_exact(16))
    {
        for c in [0, 4, 8] {
            assert!(
                (f32::from_le_bytes(a[c..c + 4].try_into()?)
                    - f32::from_le_bytes(b[c..c + 4].try_into()?))
                .abs()
                    < 1e-5
            );
        }
    }
    // 平面上一个方块正好占 16 像素。终点左侧新露出的条带不应读到旧颜色。
    options.strafe_blocks = 1.;
    session.render_frames(options, two)?;
    let hdr = session.read_hdr()?;
    for (i, pixel) in hdr.chunks_exact(16).enumerate() {
        let weight = f32::from_ne_bytes(pixel[12..16].try_into()?);
        let expected = if i % (WIDTH as usize) < 16 { 1. } else { 2. };
        assert!(
            (weight - expected).abs() < 1e-4,
            "pixel {i} weight {weight}, expected {expected}"
        );
    }
    assert_eq!(session.frame_history().accepted_frames(), 2);
    session.invalidate_history(prime_renderer::GlobalReset::ExplicitRequested);
    assert_eq!(session.frame_history().accepted_frames(), 0);
    assert_eq!(
        session.frame_history().last_reset(),
        Some(prime_renderer::GlobalReset::ExplicitRequested)
    );
    session.render_frames(options, NonZeroU32::MIN)?;
    assert!(
        session
            .read_hdr()?
            .chunks_exact(16)
            .all(|p| p[12..16] == 1f32.to_ne_bytes())
    );
    session.close()
}
