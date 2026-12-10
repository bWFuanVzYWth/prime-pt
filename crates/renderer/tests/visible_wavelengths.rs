use laser_engine::vulkan::{RayDispatch, RayOutput, RayProgram, TriangleScene};
use prime_renderer::Result;

const SIDE: u32 = 256;
const CHANNELS: usize = 4;

fn probe() -> Result<RayDispatch> {
    let out = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("visible_wavelengths.spv");
    let status =
        std::process::Command::new(std::env::var_os("SLANGC").unwrap_or_else(|| "slangc".into()))
            .args([
                "tests/visible_probe.slang",
                "-I",
                "../realtime_pt/shaders",
                "-I",
                laser_engine::openpbr::SHADER_DIR,
                "-I",
                laser_engine::color::SHADER_DIR,
                "-I",
                atmosphere::SHADER_DIR,
                "-target",
                "spirv",
                "-profile",
                "spirv_1_5",
                "-emit-spirv-directly",
                "-fvk-use-entrypoint-name",
                "-O3",
                "-o",
            ])
            .arg(&out)
            .status()?;
    assert!(
        status.success(),
        "visible wavelength probe compilation failed"
    );
    let code = std::fs::read(out)?;
    let mut dispatch = RayDispatch::new_instanced(
        None,
        winit::dpi::PhysicalSize::new(SIDE, SIDE),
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
        32,
        RayOutput::Hdr(None),
    )?;
    realtime_pt::initialize_tables(&mut dispatch)?;
    Ok(dispatch)
}

fn run(dispatch: &mut RayDispatch, mode: u32) -> Result<Vec<[f32; 4]>> {
    run_at(dispatch, mode, 0.5, 0)
}

fn run_at(
    dispatch: &mut RayDispatch,
    mode: u32,
    offset: f32,
    first_lane: u32,
) -> Result<Vec<[f32; 4]>> {
    let mut args = bytemuck::cast_slice(&[mode, offset.to_bits(), first_lane, 0]).to_vec();
    args.extend(bytemuck::cast_slice(
        &std::array::from_fn::<[f32; 4], 1, _>(|g| {
            atmosphere::Parameters::spectral_group(g)
                .unwrap()
                .solar_irradiance()
        }),
    ));
    dispatch.submit(&args)?;
    Ok(dispatch
        .read_hdr()?
        .as_chunks::<16>()
        .0
        .iter()
        .map(|pixel| {
            std::array::from_fn(|c| f32::from_le_bytes(pixel[4 * c..4 * c + 4].try_into().unwrap()))
        })
        .collect())
}

// 独立使用 PBRT 原公式的 f64 参考，而非调用生产端逆 CDF 或 PDF。
fn reference(u: f64) -> (f64, f64) {
    let nm = 538. - 138.888889 * (0.85691062 - 1.82750197 * u).atanh();
    let pdf = 0.0039398042 / (0.0072 * (nm - 538.)).cosh().powi(2);
    (nm, pdf)
}

#[test]
#[ignore = "requires Vulkan RT: PBRT wavelengths, PDFs and production sensor integration"]
fn visible_packet_matches_pbrt_and_preserves_spectral_integrals() -> Result<()> {
    let mut dispatch = probe()?;
    // 另测逆 CDF 下端点，积分网格则使用中点，避免左矩形公式的有限分辨率偏差。
    let count = f64::from(SIDE * SIDE);
    let mut integral = [0_f64; 2];
    for first in (0..CHANNELS as u32).step_by(3) {
        let lanes = (CHANNELS - first as usize).min(3);
        let boundary = run_at(&mut dispatch, 0, 0., first)?;
        let boundary_pdf = run_at(&mut dispatch, 1, 0., first)?;
        assert_eq!(
            boundary[0][3], CHANNELS as f32,
            "production default channels"
        );
        for k in 0..lanes {
            let lane = first as usize + k;
            let (expected_nm, expected_pdf) = reference(lane as f64 / CHANNELS as f64);
            assert!((f64::from(boundary[0][k]) - expected_nm).abs() < 0.003);
            assert!((f64::from(boundary_pdf[0][k]) / expected_pdf - 1.).abs() < 5e-5);
        }
        let wavelengths = run_at(&mut dispatch, 0, 0.5, first)?;
        let pdfs = run_at(&mut dispatch, 1, 0.5, first)?;
        for (i, (nm, pdf)) in wavelengths.iter().zip(&pdfs).enumerate() {
            assert_eq!(nm[3], CHANNELS as f32);
            assert_eq!(pdf[3], CHANNELS as f32);
            for k in 0..lanes {
                let lane = first as usize + k;
                let u = ((i as f64 + 0.5) / count + lane as f64 / CHANNELS as f64).fract();
                let (expected_nm, expected_pdf) = reference(u);
                assert!((360. ..=830.).contains(&nm[k]));
                assert!((f64::from(nm[k]) - expected_nm).abs() < 0.003);
                assert!((f64::from(pdf[k]) / expected_pdf - 1.).abs() < 5e-5);
                let weight = 1. / (CHANNELS as f64 * count * f64::from(pdf[k]));
                integral[0] += weight;
                integral[1] += weight * f64::from(nm[k]);
            }
        }
    }
    // 检查真实 GPU 样本的 1/p 补偿，遗漏或重复乘 1/4、误用 470 都会失败。
    for (actual, expected) in integral
        .into_iter()
        .zip([470., (830_f64.powi(2) - 360_f64.powi(2)) / 2.])
    {
        assert!(
            (actual / expected - 1.).abs() < 5e-5,
            "integral {actual} != {expected}"
        );
    }
    for mode in 2..=5 {
        let actual = run(&mut dispatch, mode)?;
        let average: [f64; 3] = std::array::from_fn(|c| {
            actual.iter().map(|pixel| f64::from(pixel[c])).sum::<f64>() / count
        });
        if mode == 2 {
            let mut xyz = [0.; 3];
            let mut y_integral = 0.;
            for nm in 360..=830 {
                let weight = if nm == 360 || nm == 830 { 0.5 } else { 1. };
                let cmf = laser_engine::color::spectrum::cie_sample(f64::from(nm));
                y_integral += cmf[1] * weight;
                for c in 0..3 {
                    xyz[c] += cmf[c] * weight;
                }
            }
            let expected =
                laser_engine::color::spectrum::xyz_to_linear_srgb(xyz.map(|v| v / y_integral));
            for c in 0..3 {
                assert!(
                    (average[c] / expected[c] - 1.).abs() < 5e-4,
                    "flat sensor {average:?} != {expected:?}"
                );
            }
        } else {
            // D65白灯、原生D65太阳和低亮度白灯都必须在同一无适应传感器下为白。
            let y = average[0] * 0.212639 + average[1] * 0.715169 + average[2] * 0.072192;
            assert!(
                average.iter().all(|v| (v / y - 1.).abs() < 0.003),
                "mode={mode}: white {average:?}"
            );
            if mode == 3 || mode == 5 {
                let target = if mode == 3 { 1. } else { 0.01 };
                assert!((y / target - 1.).abs() < 0.003, "D65 normalization {y}");
            } else {
                let target = f64::from(atmosphere::SOLAR_D65_SCALE)
                    * (360..=830)
                        .map(|nm| {
                            let w = if nm == 360 || nm == 830 { 0.5 } else { 1. };
                            laser_engine::color::spectrum::cie_sample(f64::from(nm))[1] * w
                        })
                        .sum::<f64>();
                assert!(
                    (y / target - 1.).abs() < 0.003,
                    "solar brightness {y} != {target}"
                );
            }
        }
        eprintln!("visible sensor mode={mode}: {average:?}");
    }
    dispatch.close()?;
    Ok(())
}
