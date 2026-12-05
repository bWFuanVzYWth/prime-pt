//! 固定夹具的 Fresnel／平方根提案对照；更改采样器前后使用同一入口，保留原始 HDR 和墙钟。
use prime_renderer::{OffscreenPt, ReplayRegion, ReplayScene, Result, SequenceOptions};
use std::{fs, path::PathBuf};

fn plane(y: f32, up: bool) -> [[f32; 3]; 4] {
    let mut q = [
        [-100., y, -100.],
        [100., y, -100.],
        [100., y, 100.],
        [-100., y, 100.],
    ];
    if up {
        q.reverse();
    }
    q
}

fn fixture(water: bool, panes: usize, reflection: bool) -> Result<(ReplayScene, mers::Atlas)> {
    let mut packet = Vec::new();
    for n in [64_u32, 32, u32::from(water)] {
        packet.extend(n.to_le_bytes());
    }
    if water {
        let name = b"minecraft:block/water_still";
        for n in [0_u32, 0, 32, 32, name.len() as u32] {
            packet.extend(n.to_le_bytes());
        }
        packet.extend(name);
    }
    for n in [1_u32, 1, 0] {
        packet.extend(n.to_le_bytes());
    }
    let atlas = mers::material_resources(&packet)?;
    let mut positions = Vec::new();
    let mut flags = Vec::new();
    if water {
        positions.push(plane(0., true));
        flags.push(0x1ffffff);
    } else {
        for i in 0..panes {
            let top = -(i as f32) * 0.3;
            let bottom = top - 0.1;
            let base = plane(bottom, false);
            let lid = plane(top, true);
            positions.extend([base, lid]);
            for j in 0..4 {
                let k = (j + 1) % 4;
                positions.push([
                    base[k],
                    base[j],
                    [base[j][0], top, base[j][2]],
                    [base[k][0], top, base[k][2]],
                ]);
            }
            flags.extend([0x10ffffff; 6]);
        }
    }
    let interfaces = positions.len();
    positions.extend([plane(3., false), plane(-2., true)]);
    flags.extend([
        if reflection { 0xffffff } else { 0 },
        if reflection { 0 } else { 0xffffff },
    ]);
    let mut emission = vec![0.; interfaces];
    emission.extend([f32::from(reflection), f32::from(!reflection)]);
    let mut attributes = vec![positions.len() as u32];
    attributes.extend(flags);
    for _ in 0..interfaces {
        attributes.extend([0.25_f32.to_bits(), 0.5_f32.to_bits()].repeat(4));
    }
    // 大平面上选中心 4×4 格范围的高频发光图案；主视线只看界面，不直接看到反射光源。
    for y in [3., -2.] {
        for [x, _, z] in plane(y, y < 0.) {
            attributes.extend([(0.75 + x * 0.05).to_bits(), (0.5 + z * 0.1).to_bits()]);
        }
    }
    let mut pixels = Vec::new();
    for y in 0..32 {
        for x in 0..64 {
            if x < 32 {
                pixels.extend([255, 255, 255, 0]);
            } else {
                let v = if ((x - 32) / 2 + y / 2) % 2 == 0 {
                    255
                } else {
                    32
                };
                pixels.extend([v, v, v, 255]);
            }
        }
    }
    Ok((
        ReplayScene {
            world_y: None,
            sun: [0., -1., 0.],
            camera: [
                [0., 1., 0., 0.],
                [0., -1., 0., 0.],
                [0.32, 0., 0., 0.],
                [0., 0., 0.21, 0.],
            ],
            extent: [192, 128],
            atlas_size: [64, 32],
            atlas: pixels,
            regions: vec![ReplayRegion {
                positions,
                attributes,
                emission,
                offset: [0.; 3],
            }],
        },
        atlas,
    ))
}

#[test]
#[ignore = "requires Vulkan RT; writes reproducible quality and timing captures"]
fn delta_reflection_and_transmission_quality() -> Result<()> {
    // 独立 Cargo 测试位于 build/<crate>/<hash>/out；SDK 按可执行模块位置加载。
    let exe = std::env::current_exe()?;
    let dir = exe.parent().unwrap();
    if let Some(profile) = dir
        .ancestors()
        .skip(1)
        .find(|p| p.join("sl.interposer.dll").is_file())
    {
        for name in [
            "sl.common.dll",
            "sl.dlss_d.dll",
            "nvngx_dlssd.dll",
            "sl.interposer.dll",
        ] {
            fs::copy(profile.join(name), dir.join(name))?;
        }
    }
    let out = std::env::var_os("PRIME_DELTA_OUTPUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("delta-quality"));
    let label = std::env::var("PRIME_DELTA_LABEL").unwrap_or_else(|_| "sqrt".into());
    let samples = std::env::var("PRIME_DELTA_SPP")
        .ok()
        .map(|s| s.parse())
        .transpose()?
        .unwrap_or(32_u32);
    let mut rows = String::from("scene,mode,seed,spp,elapsed_ms,file\n");
    for (name, water, panes) in [
        ("water", true, 0),
        ("glass", false, 1),
        ("three-glass", false, 3),
    ] {
        for reflection in [true, false] {
            let side = if reflection {
                "reflection"
            } else {
                "transmission"
            };
            let folder = out.join(&label).join(format!("{name}-{side}"));
            fs::create_dir_all(&folder)?;
            if label == "fresnel"
                || label == "sqrt"
                || std::env::var_os("PRIME_DELTA_REFERENCE").is_some()
            {
                let (scene, atlas) = fixture(water, panes, reflection)?;
                let mut pt = OffscreenPt::new(scene, &atlas, true)?;
                pt.set_view_fog(false);
                let stats = pt.render_frames(
                    SequenceOptions {
                        seed: 8191,
                        sample_group: 65536,
                        ..Default::default()
                    },
                    4096_u32.try_into()?,
                )?;
                let path = folder.join("reference.exr");
                pt.save(&path)?;
                pt.close()?;
                rows.push_str(&format!(
                    "{name}-{side},reference,8191,4096,{:.6},{}\n",
                    stats.elapsed.as_secs_f64() * 1000.,
                    path.display()
                ));
            }
            for rr in [false, true] {
                let (scene, atlas) = fixture(water, panes, reflection)?;
                let mut pt = if rr {
                    unsafe { OffscreenPt::new_rr(scene, &atlas, true)? }
                } else {
                    OffscreenPt::new(scene, &atlas, true)?
                };
                pt.set_view_fog(false);
                for seed in [101, 313, 577, 853] {
                    let stats = pt.render_frames(
                        SequenceOptions {
                            seed,
                            sample_group: 65536,
                            ..Default::default()
                        },
                        samples.try_into()?,
                    )?;
                    let mode = if rr { "rr" } else { "pt" };
                    let path = folder.join(format!("{mode}-{seed}.exr"));
                    pt.save(&path)?;
                    rows.push_str(&format!(
                        "{name}-{side},{mode},{seed},{samples},{:.6},{}\n",
                        stats.elapsed.as_secs_f64() * 1000.,
                        path.display()
                    ));
                }
                pt.close()?;
            }
            fs::write(out.join(&label).join("runs.csv"), &rows)?;
            eprintln!("delta quality {label}: {name}-{side} complete");
        }
    }
    Ok(())
}
