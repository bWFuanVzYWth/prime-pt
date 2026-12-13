use prime_renderer::{
    OffscreenPt, ReplayRegion, ReplayScene, Result, SamplingStrategies, SequenceOptions,
};
use std::num::NonZeroU32;

fn plane(y: f32, x: f32, half: f32, up: bool) -> [[f32; 3]; 4] {
    let mut p = [
        [x - half, y, -30.],
        [x + half, y, -30.],
        [x + half, y, 30.],
        [x - half, y, 30.],
    ];
    if up {
        p.reverse();
    }
    p
}

fn render(
    positions: Vec<[[f32; 3]; 4]>,
    flags: &[u32],
    emission: Vec<f32>,
    texel: [u8; 4],
    camera: [[f32; 4]; 4],
    sky: bool,
    sprite: Option<&str>,
) -> Result<f32> {
    // 透射率以均匀背景 0.12 为参考，视线避开有限太阳圆盘。
    let sun = if sky { [0., 0.6, -0.8] } else { [0., -1., 0.] };
    render_sun(
        positions, flags, emission, texel, camera, sun, sprite, false,
    )
}

fn render_sun(
    positions: Vec<[[f32; 3]; 4]>,
    flags: &[u32],
    emission: Vec<f32>,
    texel: [u8; 4],
    camera: [[f32; 4]; 4],
    sun: [f32; 3],
    sprite: Option<&str>,
    chain: bool,
) -> Result<f32> {
    let mut packet = Vec::new();
    for word in [1u32, 1, u32::from(sprite.is_some())] {
        packet.extend(word.to_le_bytes());
    }
    if let Some(id) = sprite {
        for word in [0u32, 0, 1, 1, id.len() as u32] {
            packet.extend(word.to_le_bytes());
        }
        packet.extend(id.bytes());
    }
    for word in [1u32, 1, 0] {
        packet.extend(word.to_le_bytes());
    }
    let atlas = mers::material_resources(&packet)?;
    let mut attributes = vec![flags.len() as u32];
    attributes.extend_from_slice(flags);
    attributes.extend(vec![0.5f32.to_bits(); 8 * flags.len()]);
    let scene = ReplayScene {
        world_y: None,
        sun,
        camera,
        extent: [48, 32],
        atlas_size: [1, 1],
        atlas: texel.to_vec(),
        regions: vec![ReplayRegion {
            positions,
            attributes,
            emission,
            offset: [0.; 3],
        }],
    };
    let mut pt = if chain {
        OffscreenPt::with_sampling(
            scene,
            &atlas,
            true,
            SamplingStrategies::default().with_specular_chain(),
        )?
    } else {
        OffscreenPt::new(scene, &atlas, true)?
    };
    pt.render_frames(
        SequenceOptions {
            roulette_start: 64,
            ..Default::default()
        },
        NonZeroU32::new(64).unwrap(),
    )?;
    let data = pt.read_hdr()?;
    pt.close()?;
    for pixel in data.chunks_exact(16) {
        assert!(
            pixel[..12]
                .chunks_exact(4)
                .all(|channel| f32::from_ne_bytes(channel.try_into().unwrap()).is_finite()),
            "non-finite HDR radiance"
        );
    }
    Ok(data
        .chunks_exact(16)
        .map(|p| f32::from_ne_bytes(p[..4].try_into().unwrap()))
        .sum::<f32>()
        / (48. * 32.))
}

#[test]
#[ignore = "requires Vulkan ray tracing"]
fn specular_chain_preserves_direct_and_specular_paths() -> Result<()> {
    // 正午太阳在两个坐标面上，四个镜像盘完全重合。漏加重叠密度会亮到约四倍。
    let sun = [0., 1., 0.];
    let glass = (1 << 28) | 0xffffff;
    let render = |floor: bool, slab: bool, chain: bool| {
        let mut positions = Vec::new();
        let mut flags = Vec::new();
        if floor {
            positions.push(plane(-1., 0., 30., true));
            flags.push(0x808080);
        }
        if slab {
            positions.extend(closed_slab(1., 2., 25.));
            flags.extend([glass; 6]);
        }
        render_sun(
            positions,
            &flags,
            vec![],
            [255; 4],
            camera(if floor { 180. } else { 0. }, false),
            sun,
            None,
            chain,
        )
    };
    let direct = render(true, false, false)?;
    let same = render(true, false, true)?;
    let transmitted = render(true, true, true)?;
    let camera_pt = render(false, true, false)?;
    let camera_chain = render(false, true, true)?;
    println!(
        "direct={direct}, enabled={same}, slab={transmitted}, camera={camera_pt}/{camera_chain}"
    );
    assert!(direct > 0. && (same / direct - 1.).abs() < 0.001);
    assert!(camera_pt > 100. && (camera_chain / camera_pt - 1.).abs() < 0.001);
    // 两个界面各反射 4%，含少量板内反射、天光和地面互反射。
    assert!((0.87..1.01).contains(&(transmitted / direct)));
    Ok(())
}

fn camera(angle: f32, underwater: bool) -> [[f32; 4]; 4] {
    let (s, c) = angle.to_radians().sin_cos();
    [
        [0., 0., 0., f32::from(underwater)],
        [s, c, 0., 0.],
        [0., 0., 0.001, 0.],
        [c * 0.001, -s * 0.001, 0., 0.],
    ]
}

// 生成绕序向外的封闭长方体，保证各个方向的反射路径也能遇到正确朝向的边界。
fn closed_slab(bottom: f32, top: f32, half: f32) -> Vec<[[f32; 3]; 4]> {
    let base = [
        [-half, bottom, -half],
        [half, bottom, -half],
        [half, bottom, half],
        [-half, bottom, half],
    ];
    let lid = base.map(|[x, _, z]| [x, top, z]);
    let mut faces = vec![base, [lid[3], lid[2], lid[1], lid[0]]];
    for i in 0..4 {
        let j = (i + 1) % 4;
        faces.push([base[j], base[i], lid[i], lid[j]]);
    }
    faces
}

#[test]
#[ignore = "requires Vulkan ray tracing"]
fn transmission_uses_the_hit_side_and_only_the_current_medium() -> Result<()> {
    let glass = (1 << 28) | 0xffffff;
    // 相机侧是水，玻璃上方是空气。若出射时弹栈回到水，远处天空会被完全吸收。
    let water_glass_air = render(
        closed_slab(0.01, 1., 30.),
        &[glass; 6],
        vec![],
        [255; 4],
        camera(0., true),
        true,
        None,
    )? / 0.12;
    let water = 1.333_f32;
    let r_wg = ((water - 1.5) / (water + 1.5)).powi(2);
    let first_pass = water.powi(2) * (1. - r_wg) * 0.96;
    // 0.01 格水的吸收及玻璃板内的多次反射只产生千分量级的修正。
    assert!(
        (water_glass_air - first_pass).abs() < 0.015,
        "water/glass/air: {water_glass_air}"
    );

    // 连续九个正面，内侧光源在第九次透射后可见。八槽栈在抵达光源前就会终止。
    let mut faces = Vec::new();
    for i in 1..=9 {
        faces.extend(closed_slab(i as f32, (20 - i) as f32, (20 - i) as f32));
    }
    let mut flags = vec![glass; faces.len()];
    let mut emission = vec![0.; faces.len()];
    faces.push(plane(10., 0., 1., false));
    flags.push(0xffffff);
    emission.push(1.);
    let light = render(
        faces,
        &flags,
        emission,
        [255; 4],
        camera(0., false),
        false,
        None,
    )?;
    assert!(light > 0.4, "light behind ninth interface: {light}");
    Ok(())
}

#[test]
#[ignore = "requires Vulkan ray tracing"]
fn glass_interfaces_follow_fresnel_snell_and_beer_lambert() -> Result<()> {
    let glass = (1 << 28) | 0xffffff;
    let reference = 96.;
    let t = ((0.6 + 0.4 * reference / 255. + 0.055) / 1.055_f32).powf(2.4);
    for d in [1., 3.] {
        let slab = vec![plane(1., 0., 30., false), plane(1. + d, 0., 30., true)];
        let actual = render(
            slab,
            &[glass; 2],
            vec![],
            [96, 96, 96, 128],
            camera(0., false),
            true,
            None,
        )? / 0.12;
        let expected = 0.96f32.powi(2) * t.powf(d) / (1. - 0.04f32.powi(2) * t.powf(2. * d));
        eprintln!("glass thickness {d}: transmittance {actual:.5}, expected {expected:.5}");
        assert!((actual - expected).abs() < 0.009);
    }
    // 45° 入射，板内横移 2 tan(asin(sin(45°)/1.5))；直穿会完全错过发光窄条。
    let hit_x = 1.5 + 2. * (45f32.to_radians().sin() / 1.5).asin().tan();
    let p = vec![
        plane(1., 0., 30., false),
        plane(3., 0., 30., true),
        plane(3.5, hit_x, 0.08, false),
    ];
    let light = render(
        p,
        &[glass, glass, 0xffffff],
        vec![0., 0., 1.],
        [255; 4],
        camera(45., false),
        false,
        None,
    )?;
    assert!(light > 0.84 && light < 0.96, "oblique slab: {light}");
    Ok(())
}

#[test]
#[ignore = "requires Vulkan ray tracing"]
fn underwater_camera_uses_measured_absorption() -> Result<()> {
    // 纯白自发光面隔离水中传播，不经过水面。参考值由实测吸收表与 D65、CIE 1931 积分。
    for (distance, expected) in [(1., 0.737), (5., 0.177), (10., -0.048)] {
        let red = render(
            vec![plane(distance, 0., 30., false)],
            &[0xffffff],
            vec![1.],
            [255; 4],
            camera(0., true),
            false,
            None,
        )?;
        assert!(
            (red - expected).abs() < 0.006,
            "water {distance} m: R={red}, expected {expected}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires Vulkan ray tracing"]
fn water_surface_totally_reflects_above_critical_angle() -> Result<()> {
    let trace = |angle| {
        render(
            vec![plane(0.5, 0., 30., true)],
            &[0x1ffffff],
            vec![],
            [255, 255, 255, 0],
            camera(angle, true),
            true,
            Some("minecraft:block/water_still"),
        )
    };
    let normal = trace(0.)?;
    let grazing = trace(60.)?;
    eprintln!("submerged: normal {normal:.5}, above critical {grazing:.5}");
    assert!(normal > 0.1 && grazing < 1e-5);
    Ok(())
}
