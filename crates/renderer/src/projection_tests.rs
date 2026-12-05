//! 用独立的 f64 针孔投影、镜面展开和斯涅尔定律校验交给 SDK 的两个 GPU 运动平面。
use super::*;
use laser_engine::streamline::Quality;
use mc_rt_surface::Camera;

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
fn material_fixture() -> Result<mers::Atlas> {
    let name = b"minecraft:block/lava_flow";
    let mut packet = bytemuck::cast_slice(&[2u32, 1, 1, 0, 0, 1, 1, name.len() as u32]).to_vec();
    packet.extend(name);
    packet.extend(bytemuck::cast_slice(&[1u32, 1, 0]));
    Ok(mers::material_resources(&packet)?)
}

const WALL: u32 = 0;
const GLASS: u32 = 1;
const MIRROR: u32 = 2;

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
    deploy_sdk()?;
    check_projection_accuracy()
}

fn deploy_sdk() -> Result<()> {
    // Cargo 的独立测试可执行文件有时位于 build/<crate>/<hash>/out。
    // Streamline 按模块位置加载签名 DLL；复用构建脚本已部署到 profile 的副本。
    let exe = std::env::current_exe()?;
    let dir = exe.parent().unwrap();
    let profile = dir
        .ancestors()
        .skip(1)
        .find(|p| p.join("sl.interposer.dll").is_file())
        .unwrap_or(dir);
    if profile != dir {
        // SDK 更新后旧测试目录仍可能含 DLL；每次使用当前构建部署的版本。
        for name in [
            "sl.common.dll",
            "sl.dlss_d.dll",
            "nvngx_dlssd.dll",
            "sl.interposer.dll",
        ] {
            let source = profile.join(name);
            let target = dir.join(name);
            // 同一测试进程的前一个 RR 用例可能仍映射着 SDK；内容一致时无需覆盖 DLL。
            if std::fs::read(&source)? != std::fs::read(&target).unwrap_or_default() {
                std::fs::copy(source, target)?;
            }
        }
    }
    Ok(())
}

fn check_projection_accuracy() -> Result<()> {
    check_output_orientation()?;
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
        let scene = fixture(&planes, previous, extent);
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
            u32::from_le_bytes([if name == "mapped-mirror" { 160 } else { 128 }, 128, 0, 85]),
        ]);
        realtime_pt::initialize_tables(&mut gpu)?;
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
            unsafe { reconstruction::prepare(&mut gpu, &mut p, Quality::Dlaa)? };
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

// 实际 RGB 动画不依赖原版 MERS 匹配。四个 sprite 分别用于界面、T 终点、R 终点和未命中区域。
fn temporal_fixture(animated: usize, interpolate: bool) -> Result<mers::Atlas> {
    let mut packet = Vec::new();
    if animated == 4 {
        let name = b"minecraft:block/lava_flow";
        packet.extend(bytemuck::cast_slice(&[
            4u32,
            1,
            1,
            2,
            0,
            1,
            1,
            name.len() as u32,
        ]));
        packet.extend(name);
        packet.extend(bytemuck::cast_slice(&[1u32, 1, 0]));
    } else {
        packet.extend(bytemuck::cast_slice(&[4u32, 1, 0, 1, 1, 0]));
    }
    let mut words = vec![0x3154494c, 4, 1, 4];
    for x in 0..4 {
        words.extend([x, 0, 1, 1]);
        if x as usize == animated {
            words.extend([
                2,
                2,
                u32::from(interpolate),
                0,
                2,
                1,
                2,
                0xff204080,
                0xff804020,
            ]);
        } else {
            words.extend([1, 0, 0, 0xffffffff]);
        }
    }
    words.extend([1, 1, 0, 1, 1, 0]); // particle/item atlas headers
    packet.extend(words.into_iter().flat_map(u32::to_le_bytes));
    Ok(mers::material_resources(&packet)?)
}

#[test]
#[ignore = "requires Vulkan RT and DLSS RR"]
fn hardware_rr_reflected_albedo_and_either_path_disocclusion() -> Result<()> {
    deploy_sdk()?;
    let full = std::env::var_os("PRIME_AUDIT_4K").is_some();
    let extent = if full { [3840, 2160] } else { [96, 64] };
    let camera = audit_camera(extent, [0.; 2], 0., 0.4);
    let cases = [
        (0, false),
        (1, false),
        (2, false),
        (3, false),
        (2, true),
        (4, false),
    ];
    let cases = if full { &cases[2..3] } else { &cases[..] };
    for &(animated, interpolate) in cases {
        let atlas = temporal_fixture(animated, interpolate)?;
        let mut scene = fixture(
            &[
                (2., false, GLASS),
                (3., true, GLASS),
                (6., false, WALL),
                (-1., true, WALL),
            ],
            camera,
            extent,
        );
        scene.atlas_size = [4, 1];
        scene.atlas = vec![
            255, 255, 255, 255, 32, 128, 64, 255, 128, 64, 32, 255, 255, 255, 255, 255,
        ];
        let n = scene.regions[0].positions.len();
        for (quad, sprite) in [0, 0, 1, 2].into_iter().enumerate() {
            for corner in 0..4 {
                let i = 1 + n + quad * 8 + corner * 2;
                scene.regions[0].attributes[i] = ((sprite as f32 + 0.5) / 4.).to_bits();
                scene.regions[0].attributes[i + 1] = 0.5f32.to_bits();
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
        if animated == 4 {
            // RGB 不动，只有 R 终点的 MERS/法线帧改变。
            let mut words = atlas.gpu_words();
            let rect = words[words[1] as usize + 2] as usize;
            assert_ne!(rect, 0);
            words[rect] = words.len() as u32 - words[0];
            words.extend([1, 1, 4, 0, 1, 1, 0, 0, 0]);
            words.extend([0, 0, 0, 0, 0, 0, 1, 1, 0, 1, 1, 0]);
            words.extend([
                0x00ff0000,
                u32::from_le_bytes([128, 128, 0, 85]),
                0x00ff0000,
                u32::from_le_bytes([160, 128, 0, 85]),
            ]);
            p.alias_offset = words.len() as u32;
            words.extend(atlas.emitter_tables());
            p.materials = gpu.replace_shader_resources(bytemuck::cast_slice(&words))?;
        }
        let pixels = (extent[0] * extent[1]) as usize;
        for (frame, tick) in [0, 0, 1, 2, 2, 2, 2].into_iter().enumerate() {
            p.frame = frame as u32;
            p.history_frames = if frame == 5 { 0 } else { frame as u32 };
            p.atlas_ticks = [tick, 0];
            // 小幅相机移动仍可复用同一可见表面，jitter 每帧由生产 prepare 更新。
            p.previous_camera = p.camera;
            if frame == 4 {
                p.camera[0][0] += 0.02;
            }
            unsafe { reconstruction::prepare(&mut gpu, &mut p, Quality::Dlaa)? };
            gpu.submit(bytemuck::bytes_of(&p))?;
            let data = gpu.read_reconstruction_auxiliary()?;
            assert_eq!(data.len(), pixels * 17);
            let changed = animated != 3 && (frame == 3 || interpolate && frame == 2);
            let expected = if frame == 0 || frame == 5 || changed {
                255
            } else {
                0
            };
            for y in extent[1] / 4..3 * extent[1] / 4 {
                for x in extent[0] / 4..3 * extent[0] / 4 {
                    let i = (y * extent[0] + x) as usize;
                    assert_eq!(
                        data[pixels * 16 + i],
                        expected,
                        "animated={animated} interpolate={interpolate} frame={frame} tick={tick} pixel=({x},{y})"
                    );
                    let decode = |v: u8| {
                        let v = f32::from(v) / 255.;
                        if v <= 0.04045 {
                            v / 12.92
                        } else {
                            ((v + 0.055) / 1.055).powf(2.4)
                        }
                    };
                    for (channel, value) in [128, 64, 32].into_iter().enumerate() {
                        let at = i * 16 + channel * 4;
                        let actual = f32::from_le_bytes(data[at..at + 4].try_into().unwrap());
                        assert!(
                            (actual - decode(value)).abs() < 1e-5,
                            "reflected albedo channel={channel}: {actual}"
                        );
                    }
                }
            }
        }
        gpu.close()?;
    }
    Ok(())
}
