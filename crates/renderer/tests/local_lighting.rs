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

enum Lamp {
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
        sun: [0., -1., 0.],
        camera: [camera[0], camera[1], [0.2, 0., 0., 0.], [0., 0., 0.2, 0.]],
        extent: [48, 32],
        atlas_size: [1, 1],
        atlas: vec![255; 4],
        regions: vec![ReplayRegion {
            positions,
            attributes,
            emission,
            offset: [0.; 3],
        }],
    };
    replay(
        Renderer::RealtimePt,
        scene,
        48,
        true,
        output,
        Default::default(),
    )?;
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
    let shadow = render(&out.join("shadow"), Lamp::Overlay, true, false)?;
    assert!(shadow.iter().all(|&v| v == 0), "occluder leaked light");
    let dark = render(&out.join("no-lights"), Lamp::Face(0.), false, false)?;
    assert!(
        dark.iter().all(|&v| v == 0),
        "empty night scene emitted light"
    );
    Ok(())
}
