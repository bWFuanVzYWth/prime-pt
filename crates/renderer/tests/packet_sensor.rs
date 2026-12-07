use laser_engine::vulkan::{RayDispatch, RayOutput, RayProgram, TriangleScene};
use prime_renderer::Result;

#[test]
#[ignore = "requires Vulkan RT: all 31 packet/sampling sensor integrals"]
fn all_packet_strategies_preserve_sensor_integrals() -> Result<()> {
    for strategy in 0..5 {
        for channels in 3..=9 {
            if strategy == 2 && channels % 3 != 0 {
                continue;
            }
            let out = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
                .join(format!("sensor-{strategy}-{channels}.spv"));
            let status = std::process::Command::new(
                std::env::var_os("SLANGC").unwrap_or_else(|| "slangc".into()),
            )
            .args([
                "tests/packet_sensor_probe.slang",
                "-I",
                "../realtime_pt/shaders",
                "-I",
                laser_engine::openpbr::SHADER_DIR,
                "-I",
                laser_engine::color::SHADER_DIR,
                "-I",
                atmosphere::SHADER_DIR,
                "-O3",
                "-g0",
                "-target",
                "spirv",
                "-profile",
                "spirv_1_5",
                "-emit-spirv-directly",
                "-fvk-use-entrypoint-name",
            ])
            .arg(format!("-DSPECTRAL_CHANNELS={channels}"))
            .arg(format!("-DSPECTRAL_STRATEGY={strategy}"))
            .arg("-o")
            .arg(&out)
            .status()?;
            assert!(status.success());
            let code = std::fs::read(&out)?;
            let mut dispatch = RayDispatch::new_instanced(
                None,
                winit::dpi::PhysicalSize::new(128, 128),
                true,
                TriangleScene {
                    triangles: &[],
                    storage: &[0; 16],
                },
                &[],
                RayProgram {
                    callables: &[],
                    raygen: &code,
                    miss: &code,
                    closest_hit: &code,
                    specialization: &[],
                    debug_info: false,
                },
                None,
                48,
                RayOutput::Hdr(None),
            )?;
            realtime_pt::initialize_tables(&mut dispatch)?;
            for mode in 2..=8 {
                let mut args = bytemuck::cast_slice(&[mode, 0_u32, 0, 0]).to_vec();
                args.extend(bytemuck::cast_slice(
                    &std::array::from_fn::<[f32; 4], 2, _>(|g| {
                        atmosphere::Parameters::spectral_group(g)
                            .unwrap()
                            .solar_irradiance()
                    }),
                ));
                dispatch.submit(&args)?;
                let data = dispatch.read_hdr()?;
                if mode == 8 {
                    for pixel in data.as_chunks::<16>().0 {
                        let error = f32::from_le_bytes(pixel[..4].try_into().unwrap());
                        assert!(
                            error.is_finite() && error < 1e-5,
                            "strategy={strategy} channels={channels}: sampled PDF {error}"
                        );
                    }
                    continue;
                }
                let actual: [f64; 3] = std::array::from_fn(|c| {
                    data.as_chunks::<16>()
                        .0
                        .iter()
                        .map(|p| {
                            f64::from(f32::from_le_bytes(p[4 * c..4 * c + 4].try_into().unwrap()))
                        })
                        .sum::<f64>()
                        / 16384.
                });
                if mode == 2 {
                    let mut xyz = [0.; 3];
                    for nm in 360..=830 {
                        let v = laser_engine::color::spectrum::cie_sample(f64::from(nm));
                        let w = if nm == 360 || nm == 830 { 0.5 } else { 1. };
                        for c in 0..3 {
                            xyz[c] += v[c] * w;
                        }
                    }
                    let expected =
                        laser_engine::color::spectrum::xyz_to_linear_srgb(xyz.map(|v| v / xyz[1]));
                    for c in 0..3 {
                        assert!(
                            (actual[c] / expected[c] - 1.).abs() < 0.003,
                            "strategy={strategy} n={channels} flat {actual:?} != {expected:?}"
                        );
                    }
                } else if mode >= 5 {
                    let mut xyz = [0.; 3];
                    let mut normalization = 0.;
                    for nm in 360..=830 {
                        let cie = laser_engine::color::spectrum::cie_sample(f64::from(nm));
                        let w = if nm == 360 || nm == 830 { 0.5 } else { 1. };
                        let blue = (550. / f64::from(nm)).powi(4);
                        let power = if mode == 5 {
                            blue
                        } else if mode == 6 {
                            1. / (1. + (-(f64::from(nm) - 570.) / 12.).exp())
                        } else {
                            (-4. * blue).exp()
                        };
                        normalization += cie[1] * w;
                        for c in 0..3 {
                            xyz[c] += cie[c] * power * w;
                        }
                    }
                    let expected = laser_engine::color::spectrum::xyz_to_linear_srgb(
                        xyz.map(|v| v / normalization),
                    );
                    for c in 0..3 {
                        assert!(
                            (actual[c] - expected[c]).abs() < 0.001 * expected[c].abs().max(1.),
                            "strategy={strategy} n={channels} mode={mode} spectrum {actual:?} != {expected:?}"
                        );
                    }
                } else {
                    let y = actual[0] * 0.212639 + actual[1] * 0.715169 + actual[2] * 0.072192;
                    assert!(
                        actual.iter().all(|v| (v / y - 1.).abs() < 0.003),
                        "strategy={strategy} n={channels} mode={mode} white {actual:?}"
                    );
                    if mode == 3 {
                        assert!((y - 1.).abs() < 0.003);
                    }
                }
            }
            dispatch.close()?;
            eprintln!("sensor validated strategy={strategy} channels={channels}");
        }
    }
    Ok(())
}
