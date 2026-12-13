//! 用独立的 f64 针孔投影、镜面展开和斯涅尔定律校验交给 SDK 的两个 GPU 运动平面。
use super::*;
use laser_engine::streamline::Quality;
use voxel_surface::Camera;

#[derive(Clone, Copy)]
enum Target {
    Plane { air: f64, glass: f64 },
    MappedMirror,
    Sky,
}

/// 平行界面保持切向波矢。以空气中射线的斜率为自变量，计算接收面的切向位移。
fn travel(slope: f64, air: f64, glass: f64) -> f64 {
    let ior = 1.5;
    air * slope + glass * slope / (ior * ior + (ior * ior - 1.) * slope * slope).sqrt()
}

fn reference(
    target: Target,
    film: [f64; 2],
    extent: [u32; 2],
    shift: [f64; 2],
    yaw: [f64; 2],
    half_width: [f64; 2],
) -> [f64; 2] {
    let [w, h] = extent.map(f64::from);
    let focal = 0.5 * w / half_width[1];
    let x = (film[0] - 0.5 * w) / focal;
    let y = (0.5 * h - film[1]) / focal;
    let (s, c) = yaw[1].sin_cos();
    let z = c - s * x;
    let mut slope = [(s + c * x) / z, y / z];
    if matches!(target, Target::MappedMirror) {
        // 平面 z=2 的光学法线向 +x 倾斜，反射接收面在 z=-1；命中点沿几何平面移动。
        let normal_x = 32.0_f64 / 127.;
        let b = 1. - 2. * normal_x.powi(2);
        let c = 2. * normal_x * (1. - normal_x.powi(2)).sqrt();
        let receiver_x = |x: f64| 2. * x + 3. * (b * x + c) / (b - c * x);
        let point_x = shift[0] + receiver_x(slope[0]);
        let point_y = shift[1] + slope[1] * (2. + 3. / (b - c * slope[0]));
        let (mut lo, mut hi) = (-16., b / c - 1e-6);
        for _ in 0..54 {
            let mid = (lo + hi) * 0.5;
            if receiver_x(mid) < point_x {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let x = (lo + hi) * 0.5;
        slope = [x, point_y / (2. + 3. / (b - c * x))];
    }
    if let Target::Plane { air, glass } = target {
        let r = slope[0].hypot(slope[1]);
        let distance = if r == 0. {
            air + glass / 1.5
        } else {
            travel(r, air, glass) / r
        };
        let point = [
            shift[0] + distance * slope[0],
            shift[1] + distance * slope[1],
        ];
        let radius = point[0].hypot(point[1]);
        let mut lo = 0.;
        let mut hi = radius / air;
        for _ in 0..54 {
            let mid = (lo + hi) * 0.5;
            if travel(mid, air, glass) < radius {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        slope = if radius == 0. {
            [0.; 2]
        } else {
            point.map(|v| v * (lo + hi) / (2. * radius))
        };
    }
    let (s, c) = yaw[0].sin_cos();
    let z = s * slope[0] + c;
    let focal = 0.5 * w / half_width[0];
    [
        0.5 * w + focal * (c * slope[0] - s) / z,
        0.5 * h - focal * slope[1] / z,
    ]
}

fn audit_camera(extent: [u32; 2], shift: [f64; 2], yaw: f64, half_width: f64) -> Camera {
    let mut cam = [[0.; 4]; 4];
    let (s, c) = yaw.sin_cos();
    cam[0] = [shift[0], shift[1], 0., 0.].map(|v| v as f32);
    cam[1] = [s, 0., c, 0.].map(|v| v as f32);
    cam[2] = [half_width * c, 0., -half_width * s, 0.].map(|v| v as f32);
    cam[3][1] = (half_width * f64::from(extent[1]) / f64::from(extent[0])) as f32;
    cam
}

// 通过现有 MERS 材质解码器安装可解析的恒定金属和法线。
// lava_flow 启用了辅助法线平面的特化，第二个纹素使用 Lambert 回退。
fn material_fixture() -> Result<voxel_material::Atlas> {
    let name = b"minecraft:block/lava_flow";
    let mut packet = bytemuck::cast_slice(&[2u32, 1, 1, 0, 0, 1, 1, name.len() as u32]).to_vec();
    packet.extend(name);
    packet.extend(bytemuck::cast_slice(&[1u32, 1, 0]));
    Ok(mers::material_resources(&packet)?)
}

const WALL: u32 = 0;
const GLASS: u32 = 1;
const MIRROR: u32 = 2;

#[test]
#[ignore = "historical eight-band Air ABI; requires a matching pre-relocation reference"]
fn environment_relocation_matches_frozen_integrator() -> Result<()> {
    // 旧快照的 Air 为96 B、八个大气节点。物理标定/ABI改变后不能把旧SPIR-V当等价参考。
    if std::mem::size_of::<voxel_pt::Air>() != 96 || atmosphere::SPECTRAL_WAVELENGTHS_NM.len() != 8
    {
        return Err("historical frozen integrator requires the 96-byte/eight-band Air ABI".into());
    }
    let reference = std::fs::read(
        std::env::var_os("PRIME_PT_REFERENCE_RAYGEN").ok_or("missing PRIME_PT_REFERENCE_RAYGEN")?,
    )?;
    let atlas = material_fixture()?;
    let extent = [48, 32];
    for (name, planes, water) in [
        ("sky", vec![], false),
        ("diffuse", vec![(4., false, WALL)], false),
        (
            "glass",
            vec![(2., false, GLASS), (2.2, true, GLASS), (4., false, WALL)],
            false,
        ),
        ("mirror", vec![(2., false, MIRROR)], false),
        ("water", vec![], true),
    ] {
        let render = |old| -> Result<Vec<f32>> {
            let mut camera = audit_camera(extent, [0.; 2], 0., 0.62);
            camera[0][3] = f32::from(water);
            let mut scene = fixture(&planes, camera, extent);
            scene.world_y = Some(63.);
            scene.sun = [
                0.,
                std::f32::consts::FRAC_1_SQRT_2,
                -std::f32::consts::FRAC_1_SQRT_2,
            ];
            let mut pt = if old {
                OffscreenPt::with_raygen(scene, &atlas, true, &reference)?
            } else {
                OffscreenPt::new(scene, &atlas, true)?
            };
            pt.set_view_fog(false);
            pt.render_frames(Default::default(), 32.try_into()?)?;
            let bytes = pt.read_hdr()?;
            pt.close()?;
            Ok(bytes
                .as_chunks::<16>()
                .0
                .iter()
                .flat_map(|p| {
                    p[..12]
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|c| f32::from_le_bytes(*c))
                })
                .collect())
        };
        // 旧 raygen 只消费 miss 的 status/distance；新 miss 的额外光谱结果被忽略。
        let old = render(true)?;
        let new = render(false)?;
        let mut squared = 0.;
        let mut energy = 0.;
        for (a, b) in old.iter().zip(&new) {
            assert!(a.is_finite() && b.is_finite(), "{name}: nonfinite result");
            squared += (f64::from(*a) - f64::from(*b)).powi(2);
            energy += f64::from(*a).powi(2);
        }
        let relative = (squared / energy.max(1e-30)).sqrt();
        eprintln!("environment relocation {name}: relative_rmse={relative:.8}");
        assert!(relative < 0.001, "{name}: relative RMSE {relative}");
    }
    Ok(())
}

fn fixture(planes: &[(f32, bool, u32)], camera: Camera, extent: [u32; 2]) -> ReplayScene {
    let mut positions = Vec::new();
    let mut attributes = vec![planes.len() as u32];
    let mut uv = Vec::new();
    for &(z, reverse, kind) in planes {
        let mut quad = [
            [-64., -64., z],
            [-64., 64., z],
            [64., 64., z],
            [64., -64., z],
        ];
        if reverse {
            quad.reverse();
        }
        positions.push(quad);
        attributes.push(0xffffff | if kind == GLASS { 1 << 28 } else { 0 });
        for [x, y, _] in quad {
            let u = if kind == MIRROR { 0.25 } else { 0.75 };
            uv.extend([(u + x * 0.001).to_bits(), (0.5 + y * 0.002).to_bits()]);
        }
    }
    attributes.extend(uv);
    ReplayScene {
        world_y: None,
        sun: [0.; 3],
        camera,
        extent,
        atlas_size: [2, 1],
        atlas: vec![255; 8],
        regions: vec![ReplayRegion {
            positions,
            attributes,
            offset: [0.; 3],
            emission: vec![],
        }],
    }
}

#[test]
#[ignore = "requires Vulkan RT and DLSS RR"]
fn hardware_rr_projection_accuracy() -> Result<()> {
    laser_engine::streamline::deploy_test_runtime()?;
    check_output_orientation()?;
    check_rr_color()?;
    check_glass_occlusion()?;
    let extent = if std::env::var_os("PRIME_AUDIT_4K").is_some() {
        [3840, 2160]
    } else {
        [768, 432]
    };
    let [w, h] = extent;
    let atlas = material_fixture()?;
    let surface = Target::Plane { air: 6., glass: 0. };
    let reflected = Target::Plane { air: 5., glass: 0. };
    let slab = Target::Plane { air: 5., glass: 1. };
    let nested = Target::Plane { air: 6., glass: 1. };
    let cases = [
        ("wall", vec![(6., false, WALL)], [surface; 2]),
        (
            "mirror",
            vec![(2., false, MIRROR), (-1., true, WALL)],
            [reflected; 2],
        ),
        (
            "mapped-mirror",
            vec![(2., false, MIRROR), (-1., true, WALL)],
            [Target::MappedMirror; 2],
        ),
        (
            "split-mapped-mirror",
            vec![(2., false, MIRROR), (2., false, MIRROR), (-1., true, WALL)],
            [Target::MappedMirror; 2],
        ),
        (
            "glass",
            vec![
                (2., false, GLASS),
                (3., true, GLASS),
                (6., false, WALL),
                (-1., true, WALL),
            ],
            [slab, reflected],
        ),
        (
            "split-glass",
            vec![
                (2., false, GLASS),
                (2., false, GLASS),
                (3., true, GLASS),
                (3., true, GLASS),
                (6., false, WALL),
                (-1., true, WALL),
            ],
            [slab, reflected],
        ),
        (
            // 两层等 IOR 玻璃在 z=2.5 处各有一面。无论 BVH 遍历顺序如何，
            // 位移都应等同于一整块玻璃，且不影响前表面反射。
            "touching-glass",
            vec![
                (2., false, GLASS),
                (2.5, true, GLASS),
                (2.5, false, GLASS),
                (3., true, GLASS),
                (6., false, WALL),
                (6., false, WALL),
                (-1., true, WALL),
            ],
            [slab, reflected],
        ),
        (
            "mirror-glass",
            vec![
                (2., false, MIRROR),
                (-0.5, true, GLASS),
                (-1.5, false, GLASS),
                (-3., true, WALL),
            ],
            [nested; 2],
        ),
        (
            "glass-sky",
            vec![(2., false, GLASS), (3., true, GLASS)],
            [Target::Sky; 2],
        ),
        (
            "reverse-glass-sky",
            vec![(-2., true, GLASS), (-3., false, GLASS)],
            [Target::Sky; 2],
        ),
        (
            "thin-slab",
            vec![
                (2., false, GLASS),
                (2.0625, true, GLASS),
                (6., false, WALL),
                (-1., true, WALL),
            ],
            [
                Target::Plane {
                    air: 5.9375,
                    glass: 0.0625,
                },
                reflected,
            ],
        ),
        ("sky", vec![(-1., true, WALL)], [Target::Sky; 2]),
        (
            "tir",
            vec![(2., true, GLASS), (-1., true, WALL)],
            [reflected; 2],
        ),
    ];
    for (name, planes, targets) in cases {
        let tir = name == "tir";
        let previous_yaw = if tir { 1.12 } else { 0.10 };
        let base_width = if tir { 0.12 } else { 0.62 };
        let reverse = name == "reverse-glass-sky";
        let rotation = if reverse { std::f64::consts::PI } else { 0. };
        let previous = audit_camera(extent, [0.; 2], previous_yaw + rotation, base_width);
        let mut scene = fixture(&planes, previous, extent);
        if name.starts_with("split-") {
            // 每个光学界面各沿斜线拆开，跨线横移不改变介质、平面或接收点。
            let end = if name == "split-glass" { 4 } else { 2 };
            for (i, quad) in scene.regions[0].positions[..end].iter_mut().enumerate() {
                for vertex in quad {
                    if (vertex[0] > 0.) == (i % 2 == 0) {
                        vertex[0] = vertex[1] * 0.5;
                    }
                }
            }
        }
        if name == "touching-glass" {
            let region = &mut scene.regions[0];
            for flags in &mut region.attributes[2..4] {
                *flags |= 1 << 25;
            }
            // 把接收墙分成相邻两个 quad。折射反求的初猜可以跨过分界线。
            for vertex in &mut region.positions[4][2..] {
                vertex[0] = 0.;
            }
            for vertex in &mut region.positions[5][..2] {
                vertex[0] = 0.;
            }
        }
        let (mut gpu, Uniforms::Path(mut p)) = replay::prepare(
            Renderer::RealtimePt,
            scene,
            extent,
            true,
            RayFeatures::default(),
            Some(&atlas),
            [0; 2],
            true,
            true,
            None,
        )?
        else {
            unreachable!()
        };
        let mut words = atlas.gpu_words();
        let rect = words[words[1] as usize] as usize;
        let preset = (words[0] + words[rect]) as usize;
        words[preset..preset + 11].copy_from_slice(&[
            1,
            1,
            0,
            0,
            1,
            1,
            0,
            0,
            0,
            255,
            u32::from_le_bytes([
                if name.ends_with("mapped-mirror") {
                    160
                } else {
                    128
                },
                128,
                0,
                85,
            ]),
        ]);
        voxel_pt::initialize_tables(&mut gpu)?;
        p.alias_offset = 0;
        p.materials = gpu.replace_shader_resources(bytemuck::cast_slice(&words))?;
        let mut errors = [Vec::new(), Vec::new()];
        for (j, shift) in [[0., 0.], [0.44, 0.07], [-3.95, -0.052]]
            .into_iter()
            .enumerate()
        {
            let yaw = [previous_yaw, previous_yaw + if j == 0 { 0. } else { 0.06 }];
            let widths = [
                base_width,
                base_width * if j == 0 { 1. } else { 0.58 / 0.62 },
            ];
            p.previous_camera = previous;
            let world_shift = [if reverse { -shift[0] } else { shift[0] }, shift[1]];
            p.camera = audit_camera(extent, world_shift, yaw[1] + rotation, widths[1]);
            p.camera[0][3] = f32::from(tir);
            p.previous_camera[0][3] = p.camera[0][3];
            p.frame = j as u32 + 1;
            p.history_frames = 1;
            unsafe { p.prepare_rr(&mut gpu, APPLICATION, Quality::Dlaa, p.frame, None)? };
            gpu.submit(bytemuck::bytes_of(&p))?;
            let packed = gpu.read_reconstruction_motion()?;
            assert_eq!(packed.len(), (w * h * 16) as usize);
            for (lane, target) in targets.into_iter().enumerate() {
                let mut visible = 0;
                for y in (3..h - 3).step_by((h / 19) as usize) {
                    for x in (3..w - 3).step_by((w / 67) as usize) {
                        let film = [
                            f64::from(x) + 0.5 + f64::from(p.rr_jitter[0]),
                            f64::from(y) + 0.5 + f64::from(p.rr_jitter[1]),
                        ];
                        let prev = reference(target, film, extent, shift, yaw, widths);
                        if !(3.0..f64::from(w) - 3.).contains(&prev[0])
                            || !(3.0..f64::from(h) - 3.).contains(&prev[1])
                        {
                            continue;
                        }
                        let i = (lane * (w * h) as usize + (y * w + x) as usize) * 8;
                        let error = [0, 1].map(|c| {
                            let offset = i + 4 * c;
                            let mv = f64::from(f32::from_le_bytes(
                                packed[offset..offset + 4].try_into().unwrap(),
                            ));
                            mv - (prev[c] - film[c])
                        });
                        let norm = error[0].hypot(error[1]);
                        assert!(norm.is_finite());
                        errors[lane].push(norm);
                        visible += 1;
                    }
                }
                // 大幅横移可令窄视场的全反射场景完全移出上一帧。
                if !tir || j < 2 {
                    assert!(visible > 0, "{name} lane={lane} shift={shift:?}");
                }
            }
        }
        gpu.close()?;
        for (lane, mut values) in errors.into_iter().enumerate() {
            values.sort_unstable_by(f64::total_cmp);
            let n = values.len();
            let max = values[n - 1];
            eprintln!(
                "{w}x{h} {name} lane={lane} n={n} p99={:.5} max={max:.5}",
                values[n * 99 / 100]
            );
            assert!(max < 1., "{name} lane={lane} max={max}");
        }
    }
    Ok(())
}

// 当前镜头从 x=1 正视玻璃后的墙。上一帧从 x=-1 观察时，中心像素对应的光线
// 在 z=1 穿过 x=-0.65 附近的遮挡条；从 x=0 观察则不会。
fn check_glass_occlusion() -> Result<()> {
    let size = [512, 288];
    let camera = audit_camera(size, [1., 0.], 0., 0.62);
    let atlas = material_fixture()?;
    let mut scene = fixture(
        &[
            (2., false, GLASS),
            (3., true, GLASS),
            (6., false, WALL),
            (1., false, WALL),
        ],
        camera,
        size,
    );
    for vertex in &mut scene.regions[0].positions[3] {
        vertex[0] = if vertex[0] < 0. { -0.8 } else { -0.5 };
    }
    let (mut gpu, Uniforms::Path(mut p)) = replay::prepare(
        Renderer::RealtimePt,
        scene,
        size,
        true,
        RayFeatures::default(),
        Some(&atlas),
        [0; 2],
        true,
        true,
        None,
    )?
    else {
        unreachable!()
    };
    let [w, h] = size;
    let index = ((h / 2 * w + w / 2) * 8) as usize;
    for (i, x) in [0., -1.].into_iter().enumerate() {
        p.previous_camera = audit_camera(size, [x, 0.], 0., 0.62);
        p.frame = i as u32 + 1;
        p.history_frames = 1;
        unsafe { p.prepare_rr(&mut gpu, APPLICATION, Quality::Dlaa, p.frame, Some([0.; 2]))? };
        gpu.submit(bytemuck::bytes_of(&p))?;
        let mv = gpu.read_reconstruction_motion()?;
        let dx = f32::from_le_bytes(mv[index..index + 4].try_into()?);
        if x == 0. {
            assert!((70.0..76.0).contains(&dx), "visible dx={dx}");
        } else {
            assert_eq!(dx, 32760., "occluded dx={dx}");
        }
    }
    gpu.close()?;
    Ok(())
}

fn check_rr_color() -> Result<()> {
    // 纯绿发光在 BT.2020 中约为 (0.329, 0.920, 0.088)。
    // 读回必须转回 BT.709，显示变换也只能消费转换后的颜色。
    let size = [768, 432];
    let camera = audit_camera(size, [0.; 2], 0., 0.62);
    let mut scene = fixture(&[(2., false, WALL)], camera, size);
    scene.regions[0].attributes[1] = 0x00ff00;
    scene.regions[0].emission = vec![1.];
    let atlas = material_fixture()?;
    let mut pt = unsafe { OffscreenPt::new_rr(scene, &atlas, true)? };
    pt.render_frames(Default::default(), std::num::NonZeroU32::new(16).unwrap())?;
    let hdr = pt.read_hdr()?;
    let display = pt.read_display()?;
    pt.close()?;
    let mut rgb = [0.; 3];
    let mut shown = [0.; 3];
    let [w, h] = size.map(|v| v as usize);
    for y in h / 4..3 * h / 4 {
        for x in w / 4..3 * w / 4 {
            let i = y * w + x;
            for c in 0..3 {
                let j = 4 * i + c;
                rgb[c] += f64::from(f32::from_le_bytes(hdr[4 * j..4 * j + 4].try_into()?));
                shown[c] += f64::from(display[j]);
            }
        }
    }
    let mean = |v: f64| v / (w * h / 4) as f64;
    let [red, green, blue] = rgb.map(mean);
    let [r, g, b] = shown.map(mean);
    eprintln!("RR green HDR={red:.4},{green:.4},{blue:.4} display={r:.2},{g:.2},{b:.2}");
    assert!((0.8..1.2).contains(&green) && red.abs() < 0.1 && blue.abs() < 0.08);
    assert!(g > 30. && r < g * 0.5 && b < g * 0.5);
    Ok(())
}

fn check_output_orientation() -> Result<()> {
    let size = [768, 432];
    let camera = audit_camera(size, [0.; 2], 0., 0.62);
    let mut scene = fixture(&[(2., false, WALL)], camera, size);
    // 上半幅为白色发光面，下半幅为空。两个公开读回接口均约定底行在前。
    for corner in &mut scene.regions[0].positions[0] {
        corner[1] = corner[1].max(0.);
    }
    scene.regions[0].emission = vec![4.];
    let atlas = material_fixture()?;
    let mut pt = unsafe { OffscreenPt::new_rr(scene, &atlas, true)? };
    pt.render_frames(Default::default(), std::num::NonZeroU32::new(4).unwrap())?;
    let hdr = pt.read_hdr()?;
    let display = pt.read_display()?;
    let [w, h] = size.map(|n| n as usize);
    assert_eq!(hdr.len(), w * h * 16);
    assert_eq!(display.len(), w * h * 4);
    for (y, bright) in [(h / 4, false), (3 * h / 4, true)] {
        let i = y * w + w / 2;
        let linear = f32::from_le_bytes(hdr[i * 16..i * 16 + 4].try_into().unwrap());
        assert!(
            if bright {
                linear > 0.5
            } else {
                linear.abs() < 0.05
            },
            "row {y}: HDR {linear}"
        );
        let red = display[i * 4];
        assert!(
            if bright { red > 100 } else { red < 32 },
            "row {y}: display {red}"
        );
    }
    pt.close()
}

#[test]
#[ignore = "requires Vulkan RT and DLSS RR; fixed GPU profiling workload"]
fn hardware_rr_optical_workload_moving() -> Result<()> {
    optical_workload(true)
}

#[test]
#[ignore = "requires Vulkan RT and DLSS RR; fixed GPU profiling workload"]
fn hardware_rr_optical_workload_static() -> Result<()> {
    optical_workload(false)
}

fn profile_terrain(name: &str, extent: [u32; 2]) -> Result<(ReplayScene, voxel_material::Atlas)> {
    use glam::DVec3;
    use terrain::{ExportResources, RectanglePacker, Terrain, VirtualSection, section_path};
    let (world, eye, target) = if name == "cavern" {
        (
            "采葛LLYSH终",
            DVec3::new(1621.678, 64.95741, 1899.56),
            DVec3::new(1620.845, 64.78, 1899.036),
        )
    } else {
        (
            "GNLXC_main_v1.0.1",
            DVec3::new(1060., 90., 295.),
            DVec3::new(1160., 98., 382.),
        )
    };
    let root = std::path::PathBuf::from("output/virtual-sections").join(world);
    let catalog = std::fs::read(root.join("catalog.bin"))?;
    let export = ExportResources::load(&root, &catalog)?;
    let atlas = mers::material_resources(&export.presets)?;
    let mut terrain = Terrain::default();
    terrain.enable_pbr();
    terrain.apply(&catalog, &mut VirtualSection::default(), 0)?;
    terrain.prepare_workers()?;
    let forward = (target - eye).normalize();
    let right = forward.cross(DVec3::Y).normalize();
    let up = right.cross(forward);
    let scale = (60f64.to_radians() * 0.5).tan();
    let camera = [
        DVec3::ZERO,
        forward,
        right * (scale * f64::from(extent[0]) / f64::from(extent[1])),
        up * scale,
    ]
    .map(|p| p.as_vec3().extend(0.).to_array());
    let mut regions = Vec::new();
    let mut packer = RectanglePacker::default();
    for (coord, key) in export.sections {
        let origin = DVec3::from_array(coord.map(|x| f64::from(x) * 64.));
        if origin.x > target.x + 128.
            || origin.x + 64. < target.x - 128.
            || origin.z > target.z + 128.
            || origin.z + 64. < target.z - 128.
        {
            continue;
        }
        let section = VirtualSection::load(&section_path(&root, coord), &key)?;
        let (positions, attributes, _, emission) = section.pack_over(None, &terrain, &mut packer);
        if !positions.is_empty() {
            regions.push(ReplayRegion {
                positions,
                attributes,
                emission,
                offset: (origin - eye).as_vec3().to_array(),
            });
        }
    }
    eprintln!(
        "profile terrain={name} regions={} quads={}",
        regions.len(),
        regions.iter().map(|r| r.positions.len()).sum::<usize>()
    );
    Ok((
        ReplayScene {
            world_y: Some(eye.y as f32),
            sun: glam::Vec3::new(0.45, 0.55, 0.7).normalize().to_array(),
            camera,
            extent,
            atlas_size: atlas.block_size(),
            atlas: export.rgba,
            regions,
        },
        atlas,
    ))
}

fn optical_workload(moving: bool) -> Result<()> {
    laser_engine::streamline::deploy_test_runtime()?;
    let extent = [1920, 1080];
    let (scene, atlas) = if let Ok(name) = std::env::var("PRIME_PROFILE_SCENE") {
        profile_terrain(&name, extent)?
    } else {
        let initial = audit_camera(extent, [0.; 2], 0., 0.62);
        let atlas = material_fixture()?;
        let scene = fixture(
            &[
                (2., false, GLASS),
                (3., true, GLASS),
                (6., false, WALL),
                (-1., true, WALL),
            ],
            initial,
            extent,
        );
        (scene, atlas)
    };
    let initial = scene.camera;
    let features = if std::env::var_os("PRIME_PROFILE_RT").is_some() {
        RayFeatures {
            opacity_micromap: true,
            shader_reorder: true,
        }
    } else {
        RayFeatures::default()
    };
    let frozen = std::env::var_os("PRIME_PROFILE_SHADER_DIR")
        .map(|dir| -> Result<Vec<Vec<u8>>> {
            let dir = std::path::PathBuf::from(dir);
            [
                if features.shader_reorder {
                    "raygen_main_omm_ser_hdr_rr.spv"
                } else {
                    "raygen_main_hdr_rr.spv"
                },
                if features.opacity_micromap {
                    "raygen_main_omm_guides.spv"
                } else {
                    "raygen_main_guides.spv"
                },
                "miss_main_guides.spv",
                "closest_hit_main_guides.spv",
            ]
            .iter()
            .map(|name| Ok(std::fs::read(dir.join(name))?))
            .collect()
        })
        .transpose()?;
    let overrides = frozen.as_ref().map(|v| {
        (
            v[0].as_slice(),
            [v[1].as_slice(), v[2].as_slice(), v[3].as_slice()],
        )
    });
    let (mut gpu, Uniforms::Path(mut p)) = replay::prepare_with_programs(
        Renderer::RealtimePt,
        scene,
        extent,
        true,
        features,
        Some(&atlas),
        [0; 2],
        true,
        true,
        None,
        overrides,
        None,
    )?
    else {
        unreachable!()
    };
    let frames = std::env::var("PRIME_GUIDE_FRAMES")
        .ok()
        .map(|v| v.parse::<u32>())
        .transpose()?
        .unwrap_or(160);
    gpu.set_stage_timing(true)?;
    let mut measurements = Vec::new();
    let start = std::time::Instant::now();
    for frame in 0..frames {
        p.previous_camera = p.camera;
        let x = if moving {
            0.5 * (frame as f64 * 0.03).sin()
        } else {
            0.
        };
        p.camera = initial;
        let shift = glam::Vec3::from_array([initial[2][0], initial[2][1], initial[2][2]])
            .normalize()
            * (x as f32);
        for i in 0..3 {
            p.camera[0][i] += shift[i];
        }
        p.frame = frame;
        p.history_frames = frame;
        unsafe { p.prepare_rr(&mut gpu, APPLICATION, Quality::Dlaa, p.frame, None)? };
        gpu.submit(bytemuck::bytes_of(&p))?;
        gpu.wait_for_frame()?;
        let times = gpu.read_stage_timing()?;
        if frame >= 32 {
            measurements.push(format!(
                "{frame},{:.6},{:.6},{:.6}",
                times.guide.as_secs_f64() * 1000.,
                times.path_trace.as_secs_f64() * 1000.,
                times.reconstruction.as_secs_f64() * 1000.
            ));
        }
    }
    eprintln!(
        "optical_workload moving={moving} frames={frames} elapsed_ms={:.3}",
        start.elapsed().as_secs_f64() * 1000.
    );
    if let Some(file) = std::env::var_os("PRIME_PROFILE_TIMINGS") {
        std::fs::write(
            file,
            format!("frame,guide_ms,pt_ms,rr_ms\n{}\n", measurements.join("\n")),
        )?;
    }
    if let Some(file) = std::env::var_os("PRIME_PROFILE_NOISY") {
        std::fs::write(file, gpu.read_reconstruction_noisy()?)?;
    }
    gpu.close()?;
    Ok(())
}

/// 固定地形、相机、抖动及路径采样身份的单变量消融。诊断签名版与采样/计时版分开编译。
#[test]
#[ignore = "requires Vulkan RT; explicit ablation shader directory"]
fn hardware_noinst_ablation() -> Result<()> {
    laser_engine::streamline::deploy_test_runtime()?;
    let dir =
        std::path::PathBuf::from(std::env::var_os("PRIME_AB_DIR").ok_or("missing PRIME_AB_DIR")?);
    let validate = std::env::var_os("PRIME_AB_VALIDATE").is_some();
    let rr = !validate && std::env::var_os("PRIME_AB_RR").is_some();
    let extent = [1920, 1080];
    let name = std::env::var("PRIME_AB_SCENE").unwrap_or_else(|_| "cavern".into());
    let (scene, atlas) = profile_terrain(&name, extent)?;
    let raygen = std::fs::read(dir.join(if validate {
        "raygen_validate.spv"
    } else if rr {
        "raygen_rr.spv"
    } else {
        "raygen_raw.spv"
    }))?;
    let entries = [
        c"finish_main",
        c"local_light_main",
        c"emission_mis_main",
        c"opaque_main",
        c"lambert_main",
        c"dielectric_main",
        c"source_main",
    ];
    let stages: Vec<Vec<u8>> = if dir.join("prune-callables").is_file() {
        Vec::new()
    } else {
        (0..7)
            .map(|i| std::fs::read(dir.join(format!("callable_{i}.spv"))))
            .collect::<std::io::Result<_>>()?
    };
    let callables: Vec<_> = stages
        .iter()
        .zip(entries)
        .map(|(spirv, entry)| CallableShader { spirv, entry })
        .collect();
    let guides: Vec<Vec<u8>> = [
        "raygen_main_omm_guides.spv",
        "miss_main_guides.spv",
        "closest_hit_main_guides.spv",
    ]
    .iter()
    .map(|n| std::fs::read(dir.join(n)))
    .collect::<std::io::Result<_>>()?;
    let overrides = Some((
        raygen.as_slice(),
        [
            guides[0].as_slice(),
            guides[1].as_slice(),
            guides[2].as_slice(),
        ],
    ));
    let (mut gpu, Uniforms::Path(mut p)) = replay::prepare_with_programs(
        Renderer::RealtimePt,
        scene,
        extent,
        validate,
        RayFeatures {
            opacity_micromap: true,
            shader_reorder: true,
        },
        Some(&atlas),
        [0; 2],
        false,
        rr,
        None,
        overrides,
        Some(&callables),
    )?
    else {
        unreachable!()
    };
    p.view_fog_enabled = 0;
    p.use_history = 0;
    gpu.set_stage_timing(true)?;
    let frames = std::env::var("PRIME_AB_FRAMES")
        .unwrap_or_else(|_| if validate { "1" } else { "128" }.into())
        .parse::<u32>()?;
    let mut csv = String::from("frame,guide_ms,pt_ms,rr_ms\n");
    for frame in 0..frames {
        p.frame = frame;
        p.history_frames = frame;
        p.previous_camera = p.camera;
        if rr {
            unsafe {
                p.prepare_rr(&mut gpu, APPLICATION, Quality::Dlaa, p.frame, Some([0.; 2]))?;
            }
        }
        gpu.submit(bytemuck::bytes_of(&p))?;
        gpu.wait_for_frame()?;
        if frame >= 32 {
            let t = gpu.read_stage_timing()?;
            csv.push_str(&format!(
                "{frame},{:.6},{:.6},{:.6}\n",
                t.guide.as_secs_f64() * 1000.,
                t.path_trace.as_secs_f64() * 1000.,
                t.reconstruction.as_secs_f64() * 1000.
            ));
        }
    }
    if let Some(path) = std::env::var_os("PRIME_AB_RESULT") {
        let path = std::path::PathBuf::from(path);
        std::fs::write(path.with_extension("csv"), csv)?;
        let raw = if rr {
            gpu.read_reconstruction_noisy()?
        } else {
            gpu.read_hdr()?
        };
        std::fs::write(
            path.with_extension(if rr { "rgba16f" } else { "rgba32f" }),
            raw,
        )?;
    }
    gpu.close()?;
    Ok(())
}
