use prime_renderer::{ReplayRegion, ReplayScene, Result};
use std::{fs::File, io::BufReader, path::Path};

type Quad = [[f32; 3]; 4];

fn floor(x: f32, y: f32, radius: f32) -> Quad {
    [
        [x - radius, y, -radius],
        [x + radius, y, -radius],
        [x + radius, y, radius],
        [x - radius, y, radius],
    ]
}

#[derive(Clone, Copy)]
enum Lamp {
    Texture,
    Face(f32),
    Rectangle,
    Overlay,
}

fn render(output: &Path, lamp: Lamp, blocked: bool, see_emitter: bool) -> Result<Vec<u8>> {
    let mut positions = vec![floor(0., 0., 1.), floor(2., 1., 0.4)];
    let mut tints = vec![0xff_ffff, 0xca2010 | (1 << 25)];
    let mut uv = vec![0.5f32.to_bits(); 8];
    let mut rules = Vec::new();
    let strength = match lamp {
        Lamp::Texture => {
            for v in uv.iter_mut().step_by(2) {
                *v = 0.25f32.to_bits();
            }
            for _ in 0..4 {
                uv.extend([0.75f32.to_bits(), 0.5f32.to_bits()]);
            }
            0.
        }
        Lamp::Face(gain) => {
            uv.extend([0.5f32.to_bits(); 8]);
            gain
        }
        Lamp::Rectangle => {
            tints[1] |= 1 << 26;
            uv.extend([0, 1, 1, 0, 2, 0, 0, 0]);
            rules.extend([0, 2, 0, 0x10001]);
            1.
        }
        Lamp::Overlay => {
            // 底图不发光，覆盖层灯级 15。选灯与可见发光使用贴层的实际颜色。
            tints[1] = 0xff_ffff | (7 << 25);
            uv.extend([0, 1, 1, 0, 2, 0, 0, 0]);
            rules.extend([6, 0x10ca2010, 0, 2, 0, 0x10001, 0, 2, 0, 0x10001]);
            0.
        }
    };
    let mut emission = vec![0., strength];
    if blocked {
        positions.push([[1., -2., -5.], [1., 4., -5.], [1., 4., 5.], [1., -2., 5.]]);
        tints.push(0);
        uv.extend([0.5f32.to_bits(); 8]);
        emission.push(0.);
    }
    let mut attributes = vec![positions.len() as u32];
    attributes.extend(tints);
    attributes.extend(uv);
    attributes.extend(rules);

    let camera = if see_emitter {
        [[2., 0.5, 0., 0.], [0., 1., 0., 0.]]
    } else {
        [[0., 1., 0., 0.], [0., -1., 0., 0.]]
    };
    let scene = ReplayScene {
        world_y: None,
        sun: [0., -1., 0.],
        camera: [camera[0], camera[1], [0.2, 0., 0., 0.], [0., 0., 0.2, 0.]],
        extent: [48, 32],
        atlas_size: [if matches!(lamp, Lamp::Texture) { 2 } else { 1 }, 1],
        atlas: vec![255; if matches!(lamp, Lamp::Texture) { 8 } else { 4 }],
        regions: vec![ReplayRegion {
            positions,
            attributes,
            emission,
            offset: [0.; 3],
        }],
    };
    let atlas = if matches!(lamp, Lamp::Texture) {
        let sprite = b"minecraft:block/glowstone";
        let mut packet = Vec::new();
        for word in [2u32, 1, 1, 1, 0, 1, 1, sprite.len() as u32] {
            packet.extend(word.to_le_bytes());
        }
        packet.extend(sprite);
        for word in [1u32, 1, 0] {
            packet.extend(word.to_le_bytes());
        }
        mers::material_resources(&packet)?
    } else {
        mers::material_resources(bytemuck::cast_slice(&[1u32, 1, 0, 1, 1, 0]))?
    };
    // 色相/亮度断言使用收敛的光谱估计；单样本的两灯族可加性由独立测试约束。
    let mut session = prime_renderer::OffscreenPt::new(scene, &atlas, true)?;
    session.render_frames(Default::default(), std::num::NonZeroU32::new(256).unwrap())?;
    if see_emitter {
        // 发光能量在显示变换之前检查，避免 DRT／泛光默认参数把物理回归变成固定 PNG 码值检查。
        for pixel in session.read_hdr()?.as_chunks::<16>().0 {
            let rgb: [f32; 3] = std::array::from_fn(|k| {
                f32::from_le_bytes(pixel[4 * k..4 * k + 4].try_into().unwrap())
            });
            assert!(
                rgb[0] > 0.5 && rgb[0] > 8. * rgb[1].max(rgb[2]),
                "emitter HDR changed: {rgb:?}"
            );
        }
    }
    session.save(&output.join("path-trace.png"))?;
    session.close()?;
    read_image(output)
}

fn read_image(output: &Path) -> Result<Vec<u8>> {
    let png = BufReader::new(File::open(output.join("path-trace.png"))?);
    let mut reader = png::Decoder::new(png).read_info()?;
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut pixels)?;
    assert_eq!(info.color_type, png::ColorType::Rgb);
    pixels.truncate(info.buffer_size());
    Ok(pixels)
}

#[test]
#[ignore = "requires Vulkan ray tracing"]
fn night_emitter_lights_receivers_and_casts_shadows() -> Result<()> {
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("local-lighting");
    let visible = render(&out.join("emitter"), Lamp::Face(1.), false, true)?;
    assert!(
        visible
            .chunks_exact(3)
            .all(|rgb| rgb[0] > 128 && u16::from(rgb[0]) > 3 * u16::from(rgb[1].max(rgb[2])))
    );
    let lit = render(&out.join("indirect-view"), Lamp::Overlay, false, false)?;
    let fixed = render(&out.join("rectangle"), Lamp::Rectangle, false, false)?;
    assert!(
        // 光谱求值的不同特化允许最后一次8bit舍入相差一级；仍逐通道逐像素检查。
        fixed.iter().zip(&lit).all(|(&a, &b)| a.abs_diff(b) <= 1),
        "fixed rectangle light differs from matching overlay"
    );
    // 小灯只占很小的立体角；显式选灯仍须让绝大多数接收点获得红光。
    let red = lit
        .chunks_exact(3)
        .filter(|p| p[0] > 4 && u16::from(p[0]) > 2 * u16::from(p[1]))
        .count();
    assert!(red > lit.len() / 3 * 95 / 100, "only {red} red pixels");
    let masked = render(&out.join("texture-only"), Lamp::Texture, false, false)?;
    let lit_receivers = masked.chunks_exact(3).filter(|p| p[0] > 0).count();
    assert!(
        lit_receivers > masked.len() / 3 * 95 / 100,
        "only {lit_receivers} receivers saw the texture-only light"
    );
    let shadow = render(&out.join("shadow"), Lamp::Overlay, true, false)?;
    assert!(shadow.iter().all(|&v| v == 0), "occluder leaked light");
    let dark = render(&out.join("no-lights"), Lamp::Face(0.), false, false)?;
    assert!(
        dark.iter().all(|&v| v == 0),
        "empty night scene emitted light"
    );
    Ok(())
}

#[test]
#[ignore = "requires Vulkan ray tracing"]
fn vanilla_materials_drive_animated_emission_and_thin_sheet_transport() -> Result<()> {
    let render = |sprite: &str, tick: u32, thin: bool, sun: [f32; 3]| -> Result<Vec<f32>> {
        let mut packet = Vec::new();
        for word in [16u32, 16, 1, 0, 0, 16, 16, sprite.len() as u32] {
            packet.extend(word.to_le_bytes());
        }
        packet.extend_from_slice(sprite.as_bytes());
        for word in [1u32, 1, 0] {
            packet.extend(word.to_le_bytes());
        }
        let atlas = mers::material_resources(&packet)?;
        let mut attributes = vec![1, 0xffffff | if thin { 7 << 29 } else { 0 }];
        for _ in 0..4 {
            attributes.extend([(10.5f32 / 16.).to_bits(), (6.5f32 / 16.).to_bits()]);
        }
        let scene = ReplayScene {
            world_y: None,
            sun,
            camera: [
                [0., -1., 0., 0.],
                [0., 1., 0., 0.],
                [0.1, 0., 0., 0.],
                [0., 0., 0.1, 0.],
            ],
            extent: [16, 16],
            atlas_size: [16, 16],
            atlas: vec![255; 16 * 16 * 4],
            regions: vec![ReplayRegion {
                positions: vec![floor(0., 0., 4.)],
                attributes,
                emission: vec![],
                offset: [0.; 3],
            }],
        };
        let mut session = prime_renderer::OffscreenPt::new(scene, &atlas, true)?;
        session.set_atlas_ticks([tick, 0]);
        session.render_frames(Default::default(), std::num::NonZeroU32::new(256).unwrap())?;
        let hdr = session.read_hdr()?;
        session.close()?;
        Ok(hdr
            .chunks_exact(16)
            .flat_map(|p| {
                p[..12]
                    .chunks_exact(4)
                    .map(|c| f32::from_ne_bytes(c.try_into().unwrap()))
            })
            .collect())
    };
    let fire = "minecraft:block/campfire_fire";
    let night = [0., -1., 0.];
    let dark = render(fire, 10, false, night)?;
    let bright = render(fire, 2, false, night)?;
    assert!(dark.iter().all(|&x| x == 0.));
    assert!(bright.iter().all(|&x| x > 0.5));
    assert_eq!(bright, render(fire, 18, false, night)?);
    let leaves = "minecraft:block/oak_leaves";
    let sun = [0., 1., 0.];
    assert!(render(leaves, 0, false, sun)?.iter().all(|&x| x == 0.));
    assert!(
        render(leaves, 0, true, sun)?
            .iter()
            .filter(|&&x| x > 0.015)
            .count()
            > 600
    );
    Ok(())
}

#[test]
#[ignore = "requires Vulkan ray tracing"]
fn one_sample_sums_local_and_solar_lighting() -> Result<()> {
    let atlas = mers::material_resources(bytemuck::cast_slice(&[1u32, 1, 0, 1, 1, 0]))?;
    // 相机只看见漫反射接收面。使用相同的 Sobol 样本，单帧即可检查两种策略的逐像素可加性。
    let render = |lamp, sun, group| -> Result<Vec<f32>> {
        let mut attributes = vec![2, 0xffffff, 0xffffff];
        attributes.extend([0.5f32.to_bits(); 16]);
        let scene = ReplayScene {
            world_y: None,
            sun,
            camera: [
                [0., 1., 0., 0.],
                [0., -1., 0., 0.],
                [0.2, 0., 0., 0.],
                [0., 0., 0.2, 0.],
            ],
            extent: [16, 16],
            atlas_size: [1, 1],
            atlas: vec![255; 4],
            regions: vec![ReplayRegion {
                positions: vec![floor(0., 0., 1.), floor(1., 1.5, 0.4)],
                attributes,
                offset: [0.; 3],
                emission: vec![0., lamp],
            }],
        };
        let mut pt = prime_renderer::OffscreenPt::new(scene, &atlas, true)?;
        pt.render_frames(
            prime_renderer::SequenceOptions {
                sample_group: Some(group),
                ..Default::default()
            },
            1u32.try_into()?,
        )?;
        let hdr = pt.read_hdr()?;
        pt.close()?;
        Ok(hdr
            .chunks_exact(16)
            .map(|p| {
                let rgb: [f32; 3] = std::array::from_fn(|k| {
                    f32::from_le_bytes(p[4 * k..4 * k + 4].try_into().unwrap())
                });
                // 线性显示RGB允许负通道；非负谱的Y亮度才是正性不变量。
                0.212639 * rgb[0] + 0.715169 * rgb[1] + 0.072192 * rgb[2]
            })
            .collect())
    };
    let sun = [0., 1., 0.];
    let local = render(4., [0.; 3], 1)?;
    let solar = render(0., sun, 1)?;
    let both = render(4., sun, 0)?;
    for ((a, b), sum) in local.into_iter().zip(solar).zip(both) {
        assert!(a > 0. && b > 0.);
        assert!(
            (sum - (a + b)).abs() <= 2e-5 * sum.max(1.),
            "local={a} sun={b} combined={sum}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires Vulkan ray tracing"]
fn emitter_alias_preserves_energy_and_finds_sparse_emission() -> Result<()> {
    let mut packet = Vec::new();
    for word in [9u32, 8, 2] {
        packet.extend(word.to_le_bytes());
    }
    for (x, width) in [(0u32, 8u32), (8, 1)] {
        for word in [x, 0, width, 8, 1] {
            packet.extend(word.to_le_bytes());
        }
        packet.push(b'x');
    }
    packet.extend([1u32, 1, 0].into_iter().flat_map(u32::to_le_bytes));
    let importance = mers::material_resources(&packet)?;
    // 空目录使用均匀提案，两次渲染共享同一张非均匀发光贴图和光树。
    packet.extend(
        [0x3154494cu32, 9, 8, 0, 1, 1, 0, 1, 1, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes),
    );
    let uniform = mers::material_resources(&packet)?;
    let render = |atlas: &voxel_material::Atlas| -> Result<(f64, f64)> {
        let mut rgba = Vec::new();
        for y in 0..8 {
            for x in 0..9 {
                let v = if x == 8 || (x == 4 && y == 3) { 255 } else { 0 };
                rgba.extend([v, v, v, 255]);
            }
        }
        let mut attributes = vec![2, 0xffffff, 0xffffff];
        for _ in 0..4 {
            attributes.extend([(8.5f32 / 9.).to_bits(), 0.5f32.to_bits()]);
        }
        for uv in [[0f32, 0.], [8. / 9., 0.], [8. / 9., 1.], [0., 1.]] {
            attributes.extend(uv.map(f32::to_bits));
        }
        let scene = ReplayScene {
            world_y: None,
            sun: [0.; 3],
            camera: [
                [0., 1., 0., 0.],
                [0., -1., 0., 0.],
                [0.001, 0., 0., 0.],
                [0., 0., 0.001, 0.],
            ],
            extent: [48, 32],
            atlas_size: [9, 8],
            atlas: rgba,
            regions: vec![ReplayRegion {
                positions: vec![floor(0., 0., 1.), floor(0., 2., 0.65)],
                attributes,
                emission: vec![0., 40.],
                offset: [0.; 3],
            }],
        };
        let mut pt = prime_renderer::OffscreenPt::new(scene, atlas, true)?;
        pt.render_frames(Default::default(), 1u32.try_into()?)?;
        let red = |b: &[u8]| {
            b.chunks_exact(16)
                .map(|p| f32::from_le_bytes(p[..4].try_into().unwrap()) as f64)
                .collect::<Vec<_>>()
        };
        let first = red(&pt.read_hdr()?);
        let n = first.len() as f64;
        let mean = first.iter().sum::<f64>() / n;
        let variance = first.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / n;
        pt.render_frames(Default::default(), 64u32.try_into()?)?;
        let energy = red(&pt.read_hdr()?).iter().sum::<f64>() / n;
        pt.close()?;
        Ok((energy, variance))
    };
    let (reference, v0) = render(&uniform)?;
    let (energy, v1) = render(&importance)?;
    eprintln!(
        "sparse emitter: uniform mean={reference} variance={v0}, alias mean={energy} variance={v1}"
    );
    assert!(reference > 0. && (energy / reference - 1.).abs() < 0.07 && v1 < v0 * 0.15);
    Ok(())
}
