use prime_renderer::{Renderer, ReplayRegion, ReplayScene, Result, replay};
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
    if matches!(lamp, Lamp::Texture) {
        let sprite = b"minecraft:block/glowstone";
        let mut packet = Vec::new();
        for word in [2u32, 1, 1, 1, 0, 1, 1, sprite.len() as u32] {
            packet.extend(word.to_le_bytes());
        }
        packet.extend(sprite);
        for word in [1u32, 1, 0] {
            packet.extend(word.to_le_bytes());
        }
        let atlas = mers::material_resources(&packet)?;
        prime_renderer::replay_with_presets(
            Renderer::RealtimePt,
            scene,
            48,
            true,
            output,
            Default::default(),
            Some(&atlas),
            [0; 2],
        )?;
    } else {
        replay(
            Renderer::RealtimePt,
            scene,
            48,
            true,
            output,
            Default::default(),
        )?;
    }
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
            .all(|rgb| rgb[0] >= 200 && rgb[1] < 60)
    );
    let lit = render(&out.join("indirect-view"), Lamp::Overlay, false, false)?;
    let fixed = render(&out.join("rectangle"), Lamp::Rectangle, false, false)?;
    assert!(
        fixed == lit,
        "fixed rectangle light differs from matching overlay"
    );
    // 小灯只占很小的立体角。显式选灯使 1 spp 下几乎每个接收点都可见红光。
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
        session.render_frames(Default::default(), std::num::NonZeroU32::new(1).unwrap())?;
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
