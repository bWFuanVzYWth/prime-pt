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
    render_regions(
        vec![region(positions, flags, emission, 0.)],
        texel,
        camera,
        sun,
        sprite,
        false,
        None,
    )
}

fn region(
    positions: Vec<[[f32; 3]; 4]>,
    flags: &[u32],
    emission: Vec<f32>,
    y: f32,
) -> ReplayRegion {
    let mut attributes = vec![flags.len() as u32];
    attributes.extend_from_slice(flags);
    attributes.extend(vec![0.5f32.to_bits(); 8 * flags.len()]);
    ReplayRegion {
        positions,
        attributes,
        emission,
        offset: [0., y, 0.],
    }
}

fn render_regions(
    regions: Vec<ReplayRegion>,
    texel: [u8; 4],
    camera: [[f32; 4]; 4],
    sun: [f32; 3],
    sprite: Option<&str>,
    chain: bool,
    max_path_rays: Option<u32>,
) -> Result<f32> {
    Ok(render_rgb(regions, texel, camera, sun, sprite, chain, max_path_rays)?[0])
}

fn test_atlas(sprite: Option<&str>) -> Result<voxel_material::Atlas> {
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
    Ok(mers::material_resources(&packet)?)
}

fn render_rgb(
    regions: Vec<ReplayRegion>,
    texel: [u8; 4],
    camera: [[f32; 4]; 4],
    sun: [f32; 3],
    sprite: Option<&str>,
    chain: bool,
    max_path_rays: Option<u32>,
) -> Result<[f32; 3]> {
    let atlas = test_atlas(sprite)?;
    let scene = ReplayScene {
        world_y: None,
        sun,
        camera,
        extent: [48, 32],
        atlas_size: [1, 1],
        atlas: texel.to_vec(),
        regions,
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
            max_path_rays,
            roulette_start: 256,
            ..Default::default()
        },
        NonZeroU32::new(64).unwrap(),
    )?;
    let data = pt.read_hdr()?;
    pt.close()?;
    let mut sum = [0.; 3];
    for pixel in data.chunks_exact(16) {
        for (total, bytes) in sum.iter_mut().zip(pixel[..12].chunks_exact(4)) {
            let value = f32::from_ne_bytes(bytes.try_into().unwrap());
            assert!(value.is_finite(), "non-finite HDR radiance");
            *total += value;
        }
    }
    Ok(sum.map(|v| v / (48. * 32.)))
}

#[test]
#[ignore = "requires Vulkan ray tracing"]
fn specular_chain_preserves_direct_and_specular_paths() -> Result<()> {
    // 正午太阳在两个坐标面上，四个镜像盘完全重合。漏加重叠密度会亮到约四倍。
    let sun = [0., 1., 0.];
    let glass = (1 << 28) | 0xffffff;
    let render = |floor: bool, slab: bool, chain: bool, limit| {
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
        render_regions(
            vec![region(positions, &flags, vec![], 0.)],
            [255; 4],
            camera(if floor { 180. } else { 0. }, false),
            sun,
            None,
            chain,
            limit,
        )
    };
    let direct = render(true, false, false, None)?;
    let same = render(true, false, true, None)?;
    let transmitted = render(true, true, true, None)?;
    let camera_pt = render(false, true, false, None)?;
    let camera_chain = render(false, true, true, None)?;
    println!(
        "direct={direct}, enabled={same}, slab={transmitted}, camera={camera_pt}/{camera_chain}"
    );
    assert!(direct > 0. && (same / direct - 1.).abs() < 0.001);
    assert!(camera_pt > 100. && (camera_chain / camera_pt - 1.).abs() < 0.001);
    // 两个界面各反射 4%，含少量板内反射、天光和地面互反射。
    assert!((0.87..1.01).contains(&(transmitted / direct)));
    // 首交保留无遮挡直射。穿板则需要相机到地面、入射面、出射面和环境共四段。
    let first = render(true, false, true, Some(1))?;
    let short = render(true, true, true, Some(3))?;
    let full = render(true, true, true, Some(4))?;
    assert!(first > 0.5 * direct);
    assert!(short < 0.1 * transmitted && full > 0.75 * transmitted);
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
fn path_limit_counts_camera_and_each_transmission() -> Result<()> {
    // 灯前每个同材质正面只增加一条射线。关闭提前轮盘，验证第 256 条仍可抵达光源。
    let lamp = |interfaces: u32, limit| {
        let mut faces = Vec::new();
        for i in 0..interfaces {
            let inset = i as f32 * 0.01;
            faces.extend(closed_slab(1. + inset, 9. - inset, 8. - inset));
        }
        let mut flags = vec![(1 << 28) | 0xffffff; faces.len()];
        let mut emission = vec![0.; faces.len()];
        faces.push(plane(5., 0., 1., false));
        flags.push(0xffffff);
        emission.push(1.);
        render_regions(
            vec![region(faces, &flags, emission, 0.)],
            [255; 4],
            camera(0., false),
            [0., -1., 0.],
            None,
            true,
            limit,
        )
    };
    assert!(lamp(0, Some(1))? > 0.9);
    for n in [1, 255] {
        let short = lamp(n, Some(n))?;
        let reached = lamp(n, Some(n + 1))?;
        eprintln!("interfaces={n} short={short} reached={reached}");
        assert_eq!(short, 0.);
        assert!(reached > 0.4);
    }
    assert_eq!(lamp(64, None)?, 0.);
    assert!(lamp(63, None)? > 0.4);
    Ok(())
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
fn stained_glass_filters_thin_panes_and_reflects_only_incident_light() -> Result<()> {
    let slab = |d: f32, rgba: [u8; 4], front_lit: bool, sun: [f32; 3], chain: bool| {
        let y = if front_lit { -1. - d } else { 1. };
        let glass = (1 << 28) | 0xffffff;
        render_rgb(
            vec![region(closed_slab(y, y + d, 30.), &[glass; 6], vec![], 0.)],
            rgba,
            camera(if front_lit { 180. } else { 0. }, false),
            sun,
            Some("minecraft:block/red_stained_glass"),
            chain,
            None,
        )
    };
    // 从暗侧看均匀天空，只有透射。薄板仍要显色，随厚度增加继续吸收。
    let sun = [0., 0.88, 0.47497368];
    let red = [153, 51, 51, 102];
    let grey = slab(0.125, [153, 153, 153, 102], false, sun, true)?;
    let pane = slab(0.125, red, false, sun, true)?;
    let block = slab(1., red, false, sun, true)?;
    let thick = slab(4., red, false, sun, true)?;
    let clear = slab(0.125, [153, 51, 51, 0], false, sun, true)?;
    // 从亮侧看黑背景，白色镜面项以外的色彩只能来自颜料反射。
    let front = slab(0.125, red, true, sun, true)?;
    let rim = slab(0.125, [153, 51, 51, 163], true, sun, true)?;
    let dark = slab(0.125, red, true, [0., -1., 0.], false)?;
    eprintln!("pane={pane:?} grey={grey:?} block={block:?} thick={thick:?} clear={clear:?}");
    eprintln!("front={front:?} rim={rim:?} dark={dark:?}");
    // 原混色的薄板红绿比约 1.41。增强相对吸收时，同峰值的灰板应保持中性且红通道接近。
    assert!(pane[0] > 1.65 * pane[1].max(pane[2]) && pane[0] < clear[0]);
    assert!((pane[0] / grey[0] - 1.).abs() < 0.05);
    assert!(grey.iter().all(|c| (c / grey[0] - 1.).abs() < 0.015));
    for i in 0..3 {
        assert!((clear[i] / 0.12 - 12. / 13.).abs() < 0.015);
        assert!(pane[i] > block[i] && block[i] > thick[i] && thick[i] > 0.);
    }
    assert!(front[0] > 3. * front[1] && rim[0] > 1.5 * front[0]);
    assert_eq!(dark, [0.; 3]);
    Ok(())
}

#[test]
#[ignore = "requires Vulkan ray tracing"]
fn seamless_glass_uses_face_center_on_both_sides_and_across_pane_edges() -> Result<()> {
    // 窄边先登记，正面由资源包覆盖。两者的中心分别是 (3, 1) 和 (1, 1)。
    let mut packet = Vec::new();
    for word in [4u32, 2, 2] {
        packet.extend(word.to_le_bytes());
    }
    for (x, width, name) in [
        (3, 1, "minecraft:block/red_stained_glass_pane_top"),
        (0, 3, "minecraft:block/red_stained_glass#optical"),
    ] {
        for word in [x, 0u32, width, 2, name.len() as u32] {
            packet.extend(word.to_le_bytes());
        }
        packet.extend(name.bytes());
    }
    packet.extend([1u32, 1, 0].into_iter().flat_map(u32::to_le_bytes));
    let atlas = mers::material_resources(&packet)?;
    let render = |x: u32| -> Result<_> {
        let mut plate = region(closed_slab(1., 1.125, 30.), &[0x10ffffff; 6], vec![], 0.);
        for uv in plate.attributes[7..].chunks_exact_mut(2) {
            uv.copy_from_slice(&[((x as f32 + 0.5) / 4.).to_bits(), 0.75f32.to_bits()]);
        }
        let mut pixels = [[0, 255, 0, 255]; 8];
        pixels[4..].copy_from_slice(&[
            [153, 51, 51, 163],
            [153, 51, 51, 102],
            [51, 51, 153, 102],
            [142, 47, 47, 230],
        ]);
        let scene = ReplayScene {
            world_y: None,
            sun: [0., 0.6, -0.8],
            camera: camera(0., false),
            extent: [32, 16],
            atlas_size: [4, 2],
            atlas: pixels.concat(),
            regions: vec![plate],
        };
        let mut pt = OffscreenPt::new(scene, &atlas, true)?;
        let frames = NonZeroU32::new(32).unwrap();
        pt.render_frames(Default::default(), frames)?;
        let uniform = pt.read_hdr()?;
        pt.set_seamless_glass(false);
        pt.render_frames(Default::default(), frames)?;
        let textured = pt.read_hdr()?;
        pt.close()?;
        Ok((uniform, textured))
    };
    let (center, original) = render(1)?;
    for x in [0, 2, 3] {
        let (uniform, textured) = render(x)?;
        assert!(uniform == center, "seamless mismatch at texel {x}");
        assert!(textured != original, "missing texture detail at texel {x}");
    }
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

#[test]
#[ignore = "requires Vulkan ray tracing"]
fn touching_glass_has_an_incoherent_air_gap() -> Result<()> {
    let glass = (1 << 28) | 0xffffff;
    let contact = glass | (1 << 25);
    // 无吸收，四层玻璃/空气交界，法向每次 F=0.04。计入所有往返的
    // 透射率为 1/(1+4F/(1-F))，两面次序不应影响信号。
    for reverse in [true, false] {
        let t = render(
            vec![
                plane(1., 0., 30., false),
                plane(2., 0., 30., reverse),
                plane(2., 0., 30., !reverse),
                plane(3., 0., 30., true),
            ],
            &[glass, contact, contact, glass],
            vec![],
            [255; 4],
            camera(0., false),
            true,
            None,
        )? / 0.12;
        eprintln!("normal gap transmission {t:.6}");
        assert!((t - 6. / 7.).abs() < 0.01);
    }
    // 光线垂直进入玻璃，以 60° 入射内部斜接缝。只有全反射才能命中右侧灯条。
    let tilted = plane(2., 0., 0.45, false).map(|[x, y, z]| [x, y + x * 3f32.sqrt(), z]);
    let mut back = tilted;
    back.reverse();
    let light = render(
        vec![
            plane(1., 0., 30., false),
            tilted,
            back,
            plane(2.25, 3f32.sqrt() / 4., 0.05, false),
        ],
        &[glass, contact, contact, 0xffffff],
        vec![0., 0., 0., 1.],
        [255; 4],
        camera(0., false),
        false,
        None,
    )?;
    eprintln!("gap TIR radiance {light:.6}");
    assert!((light - 0.96 / 2.25).abs() < 0.015);
    Ok(())
}

#[test]
#[ignore = "requires Vulkan ray tracing"]
fn reflected_glass_contact_crosses_instance_coordinates_once() -> Result<()> {
    let glass = (1 << 28) | 0xffffff;
    let contact = glass | (1 << 25);
    // 上下两个 64 格区块从同一相机位置独立取整平移，接缝两侧的局部 Y 分别为 0 和 64。
    let eye = 64.95741_f64;
    let y = (64. - eye) as f32;
    let mut view = camera(60., false);
    view[0][1] = y - 0.5;
    let x = 3f32.sqrt() * 0.5;
    let face = |height, up| plane(height, x, 0.35, up).map(|[a, b, c]| [a, b, c / 60.]);
    // 正入射第一片玻璃，再以 60° 撞上水平接缝。多反射一次就会错过下方的灯条。
    let entry = plane(y - 0.3, 0.4 * x, 0.1, false)
        .map(|[a, b, c]| [a, b - (a - 0.4 * x) * 3f32.sqrt(), c]);
    let lamp = plane(y - 0.2, 1.4 * x, 0.05, true);
    let value = render_regions(
        vec![
            region(vec![entry, lamp], &[glass, 0xffffff], vec![0., 1.], 0.),
            region(vec![face(0., false)], &[contact], vec![], y),
            region(vec![face(64., true)], &[contact], vec![], -eye as f32),
        ],
        [255; 4],
        view,
        [0., -1., 0.],
        None,
        false,
        None,
    )?;
    eprintln!("cross-instance gap TIR radiance {value:.6}");
    assert!((value - 0.96 / 2.25).abs() < 0.015);
    Ok(())
}

#[test]
#[ignore = "requires Vulkan ray tracing"]
fn dispersion_keeps_glass_contact_and_underwater_start() -> Result<()> {
    let glass = (1 << 28) | 0xffffff;
    let contact = glass | (1 << 25);
    let atlas = test_atlas(None)?;
    // 垂直入射，再以 60° 撞击玻璃接缝。所有可见波长都应全反射，
    // 接缝后方的灯不应漏入。两次求出的折射率相差一 ULP 也不能改变接缝身份。
    let tilted = plane(2., 0., 0.45, false).map(|[x, y, z]| [x, y + x * 3f32.sqrt(), z]);
    let mut back = tilted;
    back.reverse();
    let render = |region, underwater| -> Result<f32> {
        let scene = ReplayScene {
            world_y: None,
            sun: [0., -1., 0.],
            camera: camera(0., underwater),
            extent: [49, 33],
            atlas_size: [1, 1],
            atlas: vec![255; 4],
            regions: vec![region],
        };
        let mut pt = OffscreenPt::dispersive(scene, &atlas, true, SamplingStrategies::default())?;
        pt.render_frames(
            SequenceOptions {
                max_path_rays: Some(3),
                roulette_start: 256,
                ..Default::default()
            },
            NonZeroU32::new(16).unwrap(),
        )?;
        let data = pt.read_hdr()?;
        pt.close()?;
        let red = data
            .chunks_exact(16)
            .map(|p| f32::from_ne_bytes(p[..4].try_into().unwrap()));
        Ok(red.sum::<f32>() / (49. * 33.))
    };
    for (x, expected) in [(0., 0.), (3f32.sqrt() / 4., 0.96 / 2.25)] {
        let fixture = region(
            vec![
                plane(1., 0., 30., false),
                tilted,
                back,
                plane(2.25, x, 0.05, false),
            ],
            &[glass, contact, contact, 0xffffff],
            vec![0., 0., 0., 1.],
            0.,
        );
        let value = render(fixture, false)?;
        assert!(
            (value - expected).abs() < if x == 0. { 1e-6 } else { 0.02 },
            "contact {x} {value}"
        );
    }
    let lamp = region(vec![plane(5., 0., 30., false)], &[0xffffff], vec![1.], 0.);
    let red = render(lamp, true)?;
    assert!((red - 0.177).abs() < 0.006, "water {red}");
    Ok(())
}
