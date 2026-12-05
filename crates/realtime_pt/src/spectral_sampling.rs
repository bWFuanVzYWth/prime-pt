//! 启动时生成AP0响应、XYZ范数与AP0混合CDF；GPU用纹理引导和精确分段求逆。
use color::spectrum::cie_sample;
pub(crate) const WIDTH: usize = 2048;
pub(crate) const HEIGHT: usize = 8;
/// 会话独占RGBA32F表。行0为CIE/D65，1/2为逆CDF引导，3..7为五种PDF的1nm区间。
/// 区间texel为[编码CDF起点,PDF起点,PDF终点,编码CDF终点]，一次读取即可求逆或评估PDF。
/// CDF上半区存负的右侧尾积分（含-0），下半区存左侧积分，避免尾部1-CDF的f32消减。
pub(crate) struct Tables {
    pub texels: Vec<[f32; 4]>,
    pub basis_xyz: [[f32; 4]; 3],
}
fn inverse(a: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let mut b = [[0.; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            b[j][i] = a[(i + 1) % 3][(j + 1) % 3] * a[(i + 2) % 3][(j + 2) % 3]
                - a[(i + 1) % 3][(j + 2) % 3] * a[(i + 2) % 3][(j + 1) % 3];
        }
    }
    let det = (0..3).map(|i| a[0][i] * b[i][0]).sum::<f64>();
    b.map(|row| row.map(|x| x / det))
}
fn product(a: [[f64; 3]; 3], b: [f64; 3]) -> [f64; 3] {
    a.map(|row| (0..3).map(|i| row[i] * b[i]).sum())
}

struct Distribution {
    pdf: Vec<f64>,
    cdf: Vec<f64>,
    tail: Vec<f64>,
}
impl Distribution {
    fn new(mut pdf: Vec<f64>) -> Self {
        let integral: f64 = pdf.windows(2).map(|p| (p[0] + p[1]) * 0.5).sum();
        assert!(integral > 0. && pdf.iter().all(|p| p.is_finite() && *p >= 0.));
        for p in &mut pdf {
            *p /= integral;
        }
        let mut cdf = vec![0.; pdf.len()];
        for i in 1..cdf.len() {
            cdf[i] = cdf[i - 1] + (pdf[i - 1] + pdf[i]) * 0.5;
        }
        *cdf.last_mut().unwrap() = 1.;
        let mut tail = vec![0.; pdf.len()];
        for i in (0..pdf.len() - 1).rev() {
            tail[i] = tail[i + 1] + (pdf[i] + pdf[i + 1]) * 0.5;
        }
        Self { pdf, cdf, tail }
    }
    fn inverse(&self, u: f64) -> f64 {
        if u <= 0. {
            return 360.;
        }
        if u >= 1. {
            return 360.
                + self
                    .pdf
                    .iter()
                    .rposition(|p| *p > 0.)
                    .unwrap()
                    .saturating_add(1)
                    .min(470) as f64;
        }
        let k = self.cdf.partition_point(|v| *v <= u).clamp(1, 470);
        let area = (u - self.cdf[k - 1]).max(0.);
        let a = self.pdf[k - 1];
        let dy = self.pdf[k] - a;
        let t = if dy.abs() <= f64::EPSILON {
            area / a.max(f64::MIN_POSITIVE)
        } else {
            2. * area / (a + (a * a + 2. * dy * area).max(0.).sqrt()).max(f64::MIN_POSITIVE)
        };
        359. + k as f64 + t.clamp(0., 1.)
    }
}
impl Tables {
    /// 借用473行传感器标定；输出独占表，无共享缓存。所有PDF归一化，覆盖其非零响应。
    pub(crate) fn new(observer: &[[f32; 4]]) -> Self {
        assert_eq!(observer.len(), 473);
        let cmf: Vec<_> = (360..=830).map(|nm| cie_sample(f64::from(nm))).collect();
        let mut white = [0.; 3];
        let mut y_integral = 0.;
        for (i, v) in cmf.iter().enumerate() {
            let w = if i == 0 || i == 470 { 0.5 } else { 1. };
            y_integral += v[1] * w;
            for c in 0..3 {
                white[c] += v[c] * v[3] * w;
            }
        }
        white = white.map(|x| x / white[1]);
        let primary = [[0.7347, 0.2653], [0., 1.], [0.0001, -0.077]];
        let p: [[f64; 3]; 3] = std::array::from_fn(|row| {
            std::array::from_fn(|col| {
                let [x, y] = primary[col];
                match row {
                    0 => x / y,
                    1 => 1.,
                    _ => (1. - x - y) / y,
                }
            })
        });
        let scale = product(inverse(p), white);
        let to_xyz: [[f64; 3]; 3] =
            std::array::from_fn(|i| std::array::from_fn(|j| p[i][j] * scale[j]));
        let from_xyz = inverse(to_xyz);
        let responses: Vec<_> = cmf
            .iter()
            .map(|v| {
                product(from_xyz, [v[0], v[1], v[2]]).map(|x| {
                    assert!(x >= -1e-9, "negative AP0 response");
                    x.max(0.)
                })
            })
            .collect();
        let integrals: [f64; 3] = std::array::from_fn(|c| {
            responses
                .windows(2)
                .map(|p| (p[0][c] + p[1][c]) * 0.5)
                .sum()
        });
        let mut distributions: Vec<_> = (0..3)
            .map(|c| Distribution::new(responses.iter().map(|p| p[c]).collect()))
            .collect();
        // 平坦光谱下独立单波长XYZ总方差的最优PDF，采用1nm分段线性近似。
        distributions.push(Distribution::new(
            cmf.iter()
                .map(|p| (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt())
                .collect(),
        ));
        let mix = (0..471)
            .map(|i| (0..3).map(|c| distributions[c].pdf[i]).sum::<f64>() / 3.)
            .collect();
        distributions.push(Distribution::new(mix));
        let mut texels = vec![[0.; 4]; WIDTH * HEIGHT];
        texels[..471].copy_from_slice(&observer[..471]);
        for i in 0..WIDTH {
            let u = i as f64 / (WIDTH - 1) as f64;
            for c in 0..4 {
                texels[WIDTH + i][c] = distributions[c].inverse(u) as f32;
            }
            texels[2 * WIDTH + i][0] = distributions[4].inverse(u) as f32;
        }
        for (d, dist) in distributions.iter().enumerate() {
            for i in 0..470 {
                texels[(3 + d) * WIDTH + i] = [
                    if dist.cdf[i] <= 0.5 {
                        dist.cdf[i] as f32
                    } else {
                        -dist.tail[i] as f32
                    },
                    dist.pdf[i] as f32,
                    dist.pdf[i + 1] as f32,
                    if dist.cdf[i + 1] <= 0.5 {
                        dist.cdf[i + 1] as f32
                    } else {
                        -dist.tail[i + 1] as f32
                    },
                ];
            }
        }
        let basis_xyz = std::array::from_fn(|c| {
            [
                (to_xyz[0][c] * integrals[c] / y_integral) as f32,
                (to_xyz[1][c] * integrals[c] / y_integral) as f32,
                (to_xyz[2][c] * integrals[c] / y_integral) as f32,
                0.,
            ]
        });
        Self { texels, basis_xyz }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normalized_cdfs_roundtrip_tails_and_preserve_ap0_integral() {
        let t = Tables::new(&crate::sensor::observer_table());
        assert_eq!(t.texels.len(), WIDTH * HEIGHT);
        for d in 0..5 {
            let row = &t.texels[(3 + d) * WIDTH..(3 + d) * WIDTH + 470];
            assert_eq!(row[0][0], 0.);
            assert!(row[469][3].is_sign_negative() && row[469][3] == 0.);
            assert!(row.windows(2).all(|p| p[0][3] == p[1][0]));
            let area: f64 = row.iter().map(|p| 0.5 * f64::from(p[1] + p[2])).sum();
            assert!((area - 1.).abs() < 2e-7);
            for u in [0., 1e-7, 1e-5, 0.01, 0.3, 0.5, 0.9, 0.999, 1. - 1e-7] {
                let delta = |cdf: f64| {
                    if cdf.is_sign_negative() {
                        (u - 1.) - cdf
                    } else {
                        u - cdf
                    }
                };
                let bin = row
                    .partition_point(|p| delta(f64::from(p[3])) >= 0.)
                    .min(469);
                let [cdf, a, b, end] = row[bin].map(f64::from);
                assert!(delta(cdf) >= 0. && delta(end) < 0.);
                let dy = b - a;
                let area = delta(cdf);
                let x = if dy.abs() < 1e-20 {
                    area / a
                } else {
                    2. * area / (a + (a * a + 2. * dy * area).max(0.).sqrt())
                };
                assert!((-0.001..=1.001).contains(&x), "d={d} u={u} x={x}");
                assert!((a * x + 0.5 * dy * x * x - area).abs() < 1e-12);
            }
        }
        let xyz: [f64; 3] =
            std::array::from_fn(|c| t.basis_xyz.iter().map(|p| f64::from(p[c])).sum());
        assert!((xyz[1] - 1.).abs() < 1e-7);
        for c in 0..4 {
            assert!(
                t.texels[WIDTH..2 * WIDTH]
                    .windows(2)
                    .all(|p| p[0][c] <= p[1][c])
            );
        }
    }
}
