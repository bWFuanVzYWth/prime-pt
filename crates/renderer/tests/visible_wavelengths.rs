use laser_engine::vulkan::{RayDispatch, RayOutput, RayProgram, TriangleScene};
use prime_renderer::Result;

const SIDE: u32 = 256;

fn probe() -> Result<RayDispatch> {
    let out = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("visible_wavelengths.spv");
    let status =
        std::process::Command::new(std::env::var_os("SLANGC").unwrap_or_else(|| "slangc".into()))
            .args([
                "tests/visible_probe.slang",
                "-I",
                "../realtime_pt/shaders",
                "-I",
                laser_engine::color::SHADER_DIR,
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
    run_at(dispatch, mode, 0.5)
}

fn run_at(dispatch: &mut RayDispatch, mode: u32, offset: f32) -> Result<Vec<[f32; 4]>> {
    let mut args = bytemuck::cast_slice(&[mode, offset.to_bits(), 0_u32, 0]).to_vec();
    args.extend(bytemuck::cast_slice(
        &atmosphere::Parameters::earth().solar_irradiance(),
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
    let boundary = run_at(&mut dispatch, 0, 0.)?;
    let boundary_pdf = run_at(&mut dispatch, 1, 0.)?;
    for lane in 0..4 {
        let (expected_nm, expected_pdf) = reference(lane as f64 / 4.);
        assert!((f64::from(boundary[0][lane]) - expected_nm).abs() < 0.003);
        assert!((f64::from(boundary_pdf[0][lane]) / expected_pdf - 1.).abs() < 5e-5);
    }
    let wavelengths = run(&mut dispatch, 0)?;
    let pdfs = run(&mut dispatch, 1)?;
    let count = f64::from(SIDE * SIDE);
    let mut integral = [0_f64; 2];
    for (i, (nm, pdf)) in wavelengths.iter().zip(&pdfs).enumerate() {
        for lane in 0..4 {
            let u = ((i as f64 + 0.5) / count + lane as f64 / 4.).fract();
            let (expected_nm, expected_pdf) = reference(u);
            assert!((360. ..=830.).contains(&nm[lane]));
            assert!((f64::from(nm[lane]) - expected_nm).abs() < 0.003);
            assert!((f64::from(pdf[lane]) / expected_pdf - 1.).abs() < 5e-5);
            let weight = 1. / (4. * count * f64::from(pdf[lane]));
            integral[0] += weight;
            integral[1] += weight * f64::from(nm[lane]);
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
    for mode in 2..=4 {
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
            // D65 重建应为白；原生太空太阳还必须经过原有固定白点适应。
            let y = average[0] * 0.212639 + average[1] * 0.715169 + average[2] * 0.072192;
            assert!(
                average.iter().all(|v| (v / y - 1.).abs() < 0.003),
                "mode={mode}: white {average:?}"
            );
            if mode == 3 {
                assert!((y - 1.).abs() < 0.003, "D65 normalization {y}");
            }
        }
        eprintln!("visible sensor mode={mode}: {average:?}");
    }
    dispatch.close()?;
    Ok(())
}
