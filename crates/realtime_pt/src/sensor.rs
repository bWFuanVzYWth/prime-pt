//! D65观看白点：RGB发光体与太空太阳共用同一完整D65谱，不做全局太阳白点适应。
use color::spectrum::cie_sample;

/// 会话独占表：0..470为归一CIE/D65；471为CIE Y积分与太阳D65尺度；472/473为两组求解使用的太阳节点。
/// 原生大气先除以该太阳节点重建传输，再乘完整D65；所有光源统一直接转线性BT.709。
pub(crate) fn observer_table() -> Vec<[f32; 4]> {
    let y_integral: f64 = (0..=470)
        .map(|i| cie_sample(360. + f64::from(i))[1] * if i == 0 || i == 470 { 0.5 } else { 1. })
        .sum();
    let mut table = Vec::with_capacity(474);
    for i in 0..=470 {
        let nm = 360. + f64::from(i);
        let cmf = cie_sample(nm);
        table.push([
            cmf[0] as f32 / y_integral as f32,
            cmf[1] as f32 / y_integral as f32,
            cmf[2] as f32 / y_integral as f32,
            color::rgb_spectrum::d65_normalized(nm as f32),
        ]);
    }
    table.push([y_integral as f32, atmosphere::SOLAR_D65_SCALE, 0., 0.]);
    for group in 0..2 {
        table.push(
            atmosphere::Parameters::spectral_group(group)
                .unwrap()
                .solar_irradiance(),
        );
    }
    table
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn d65_solar_and_rgb_white_share_the_same_sensor_without_adaptation() {
        let table = observer_table();
        let mut xyz = [0_f64; 3];
        for (i, row) in table[..471].iter().enumerate() {
            let weight = if i == 0 || i == 470 { 0.5 } else { 1. };
            for c in 0..3 {
                xyz[c] += f64::from(row[c]) * f64::from(row[3]) * weight;
            }
        }
        let rgb = color::spectrum::xyz_to_linear_srgb(xyz);
        assert!(
            rgb.iter().all(|v| (v - 1.).abs() < 3e-4),
            "D65 white {rgb:?}"
        );
        // 无大气时八个节点的传输均为1，太阳只比RGB白灯多一个公共强度尺度。
        for (k, nm) in atmosphere::SPECTRAL_WAVELENGTHS_NM.into_iter().enumerate() {
            let expected = color::rgb_spectrum::d65_normalized(f32::from(nm)) * table[471][1];
            assert!((table[472 + k / 4][k % 4] / expected - 1.).abs() < 2e-7);
        }
    }
}
