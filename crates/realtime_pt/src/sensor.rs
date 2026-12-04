//! 固定观看白点的传感器标定；仅创建会话时积分，不随太阳高度或路径变化。
use color::spectrum::{bradford_adaptation, cie_sample, xyz_to_linear_srgb};

fn native_solar(nm: f64) -> f64 {
    let nodes = atmosphere::WAVELENGTHS_NM.map(f64::from);
    let solar = atmosphere::Parameters::earth()
        .solar_irradiance()
        .map(f64::from);
    let i = if nm < nodes[1] {
        0
    } else if nm < nodes[2] {
        1
    } else {
        2
    };
    let t = (nm / nodes[i]).ln() / (nodes[i + 1] / nodes[i]).ln();
    (solar[i].ln() * (1. - t) + solar[i + 1].ln() * t).exp()
}

fn solar_white() -> [f64; 3] {
    let mut xyz = [0.; 3];
    for i in 0..=470 {
        let nm = 360. + f64::from(i);
        let weight = native_solar(nm) * if i == 0 || i == 470 { 0.5 } else { 1. };
        let cmf = cie_sample(nm);
        for k in 0..3 {
            xyz[k] += cmf[k] * weight;
        }
    }
    xyz.map(|v| v / xyz[1])
}

/// 会话独占的观察者表：0..470为归一CIE/D65，471为Y积分和太阳白点，472..474为传感器矩阵行。
/// Earth 使用固定太空太阳白点到D65；旧simple场景保持D65，二者不改变传输中的原生谱。
pub(crate) fn observer_table() -> Vec<[f32; 4]> {
    let white = solar_white();
    let target = [0.3127 / 0.329, 1., (1. - 0.3127 - 0.329) / 0.329];
    let adaptation = bradford_adaptation(white, target).expect("valid Earth solar white");
    let columns: [[f64; 3]; 3] =
        std::array::from_fn(|j| xyz_to_linear_srgb(std::array::from_fn(|i| adaptation[i][j])));
    let y_integral: f64 = (0..=470)
        .map(|i| cie_sample(360. + f64::from(i))[1] * if i == 0 || i == 470 { 0.5 } else { 1. })
        .sum();
    let mut table = Vec::with_capacity(475);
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
    table.push([
        y_integral as f32,
        white[0] as f32,
        white[1] as f32,
        white[2] as f32,
    ]);
    for i in 0..3 {
        table.push([
            columns[0][i] as f32,
            columns[1][i] as f32,
            columns[2][i] as f32,
            0.,
        ]);
    }
    table
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extraterrestrial_solar_white_is_neutral_with_uploaded_sensor_rows() {
        let table = observer_table();
        let mut xyz = [0_f64; 3];
        for (i, row) in table[..471].iter().enumerate() {
            let weight = native_solar(360. + i as f64) * if i == 0 || i == 470 { 0.5 } else { 1. };
            for (k, v) in xyz.iter_mut().enumerate() {
                *v += f64::from(row[k] * table[471][0]) * weight;
            }
        }
        let unbalanced = xyz_to_linear_srgb(xyz.map(|v| v / xyz[1]));
        assert!(unbalanced[0] > 1.08 && unbalanced[1] < 0.98);
        for row in &table[472..475] {
            let channel: f64 = (0..3).map(|k| f64::from(row[k]) * xyz[k] / xyz[1]).sum();
            assert!((channel - 1.).abs() < 2e-7, "solar white channel={channel}");
        }
    }
}
