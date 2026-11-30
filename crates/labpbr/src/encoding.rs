/// 平坦法线、零分布宽度、IOR 1.5 的缺省辅助纹素。
pub const DEFAULT_AUX: [u8; 4] = [128, 128, 0, 85];

pub(crate) fn encode(value: f64) -> u8 {
    (value * 255.).round().clamp(0., 255.) as u8
}
pub(crate) fn encode_ior(ior: f64) -> u8 {
    encode((ior - 1.) / 1.5)
}
fn encode_normal(value: f64) -> u8 {
    (128. + 127. * value).round().clamp(1., 255.) as u8
}
fn direction(pixel: [u8; 4]) -> [f64; 3] {
    let x = (f64::from(pixel[0]) - 128.) / 127.;
    let y = (f64::from(pixel[1]) - 128.) / 127.;
    unit([x, y, (1. - x * x - y * y).max(0.).sqrt()])
}
pub(crate) fn unit(vector: [f64; 3]) -> [f64; 3] {
    let length = vector.iter().map(|v| v * v).sum::<f64>().sqrt();
    if length == 0. {
        [0., 0., 1.]
    } else {
        vector.map(|v| v / length)
    }
}

pub(crate) fn lab_f0(source: u8) -> f64 {
    if source <= 229 {
        (f64::from(source) / 255.).clamp(0.02, 0.17)
    } else {
        0.04
    }
}
pub(crate) fn lab_ior(source: u8) -> f64 {
    let f0 = lab_f0(source);
    let root = f0.sqrt();
    (1. + root) / (1. - root)
}
pub(crate) fn lab_ior_byte(source: u8) -> u8 {
    encode_ior(lab_ior(source))
}
pub(crate) fn lab_mers(pixel: [u8; 4]) -> [f64; 4] {
    [
        if (230..=237).contains(&pixel[1]) || pixel[1] == 255 {
            1.
        } else {
            0.
        },
        if pixel[3] == 255 {
            0.
        } else {
            f64::from(pixel[3]) / 254.
        },
        f64::from(255 - pixel[0]) / 255.,
        f64::from(pixel[2].saturating_sub(65)) / 190.,
    ]
}
pub(crate) fn srgb_decode(value: f64) -> f64 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}
pub(crate) fn srgb_encode(value: f64) -> f64 {
    if value <= 0.0031308 {
        value * 12.92
    } else {
        1.055 * value.powf(1. / 2.4) - 0.055
    }
}
pub(crate) fn standard_f0(source: u8) -> Option<[f64; 3]> {
    let (eta, k) = match source {
        230 => ([2.9114, 2.9497, 2.5845], [3.0893, 2.9318, 2.7670]),
        231 => ([0.18299, 0.42108, 1.3734], [3.4242, 2.3459, 1.7704]),
        232 => ([1.3456, 0.96521, 0.61722], [7.4746, 6.3995, 5.3031]),
        233 => ([3.1071, 3.1812, 2.3230], [3.3314, 3.3291, 3.1350]),
        234 => ([0.27105, 0.67693, 1.3164], [3.6092, 2.6248, 2.2921]),
        235 => ([1.9100, 1.8300, 1.4400], [3.5100, 3.4000, 3.1800]),
        236 => ([2.3757, 2.0847, 1.8453], [4.2655, 3.7153, 3.1365]),
        237 => ([0.15943, 0.14512, 0.13547], [3.9291, 3.1900, 2.3808]),
        _ => return None,
    };
    Some(std::array::from_fn(|i| {
        ((eta[i] - 1.) * (eta[i] - 1.) + k[i] * k[i])
            / ((eta[i] + 1.) * (eta[i] + 1.) + k[i] * k[i])
    }))
}

/// 资源准备阶段复用的 GGX 法线分布长度表，不持有纹理或设备。
pub struct Decoder {
    lengths: [f64; 256],
}
impl Default for Decoder {
    fn default() -> Self {
        Self {
            lengths: std::array::from_fn(|i| {
                if i == 0 {
                    return 1.;
                }
                if i == 255 {
                    return 2. / 3.;
                }
                let alpha = (i as f64 / 255.).powi(2);
                let a = (1. - alpha * alpha).sqrt();
                (a - alpha * alpha * 0.5 * ((1. + a) / (1. - a)).ln()) / (a * a * a)
            }),
        }
    }
}
impl Decoder {
    fn distribution(&self, length: f64) -> u8 {
        let table = &self.lengths;
        if length >= 1. {
            return 0;
        }
        if length <= table[255] {
            return 255;
        }
        let mut lower = 0;
        let mut upper = 255;
        while upper - lower > 1 {
            let mid = (lower + upper) / 2;
            if table[mid] > length {
                lower = mid;
            } else {
                upper = mid;
            }
        }
        if table[lower] - length <= length - table[upper] {
            lower as u8
        } else {
            upper as u8
        }
    }
    pub(crate) fn normal_pixel(&self, mean: [f64; 3], ior: u8) -> [u8; 4] {
        let length = mean.iter().map(|v| v * v).sum::<f64>().sqrt();
        let direction = unit(mean);
        [
            encode_normal(direction[0]),
            encode_normal(direction[1]),
            self.distribution(length),
            ior,
        ]
    }

    /// 按原版辅助图协议插值方向与分布；IOR 来自当前帧。
    pub fn blend_auxiliary(&self, a: [u8; 4], b: [u8; 4], progress: u16) -> [u8; 4] {
        let progress = u32::from(progress.min(1000));
        let x = direction(a);
        let y = direction(b);
        let wx = self.lengths[a[2] as usize] * f64::from(1000 - progress) / 1000.;
        let wy = self.lengths[b[2] as usize] * f64::from(progress) / 1000.;
        self.normal_pixel(std::array::from_fn(|i| x[i] * wx + y[i] * wy), a[3])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distribution_inverts_the_full_length_table() {
        let decoder = Decoder::default();
        assert_eq!(decoder.lengths[0], 1.);
        assert_eq!(decoder.lengths[255], 2. / 3.);
        for (i, &length) in decoder.lengths.iter().enumerate() {
            if i > 0 {
                assert!(decoder.lengths[i - 1] > length);
            }
            assert_eq!(decoder.distribution(length), i as u8);
        }
    }
}
