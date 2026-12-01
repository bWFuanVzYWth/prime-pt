use atmosphere::{MEDIUM, Parameters};
use bytemuck::{Pod, Zeroable};
#[path = "earth_grid.rs"]
mod grid;
use grid::*;

const SKY: &[u8; HEIGHTS.len() * ELEVATIONS.len() * 3 * WIDTH * ROWS * 8] =
    include_bytes!("../data/earth-sky.le");
const TAU: &[u8] = include_bytes!("../data/earth-tau.le");

/// 静态天空与相函数共用一次设备上传，地址在渲染会话内有效。
pub fn sky_resources() -> impl Iterator<Item = u32> {
    SKY.chunks_exact(4)
        .chain(MEDIUM.chunks_exact(4))
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
}

/// 对应着色器空气参数。地形邻域以观察高度的局部介质近似，四波长保留到积分结束。
#[repr(C)]
#[derive(Clone, Copy, Default, Zeroable, Pod)]
pub struct Air {
    sky: u64,
    phase: u64,
    slices: [u32; 2],
    blend: [f32; 2],
    settings: [f32; 4],
    irradiance: [f32; 4],
    solar_rgb: [f32; 4],
    solar_spectrum: [f32; 4],
    extinction: [f32; 4],
    scattering: [[f32; 4]; 5],
    matrix: [[f32; 4]; 4],
}

fn interval(nodes: &[f32], value: f32) -> (usize, f32) {
    let i = nodes
        .partition_point(|x| *x < value)
        .saturating_sub(1)
        .min(nodes.len() - 2);
    (
        i,
        ((value - nodes[i]) / (nodes[i + 1] - nodes[i])).clamp(0., 1.),
    )
}

impl Air {
    /// 根据绝对海拔与太阳高度建立当前帧的查表坐标、太阳光谱与局部介质系数。
    /// world_y 是方块坐标，海平面 63 格对应旧版的 0.5 km。零太阳关闭天光。
    pub fn earth(address: u64, world_y: f32, sun: [f32; 3]) -> Self {
        let p = Parameters::earth();
        let words = p.words();
        let h = (0.5 + (world_y - 63.) * 0.001).clamp(HEIGHTS[0], HEIGHTS[2]);
        let radius = f32::from_bits(words[11]);
        let horizon = -(h * (2. * radius + h)).sqrt() / (radius + h);
        let mu = sun[1].clamp(-1., 1.);
        let elevation = mu.asin().to_degrees();
        let (layer, hf) = interval(&HEIGHTS, h);
        let (angle, sf) = interval(&ELEVATIONS, elevation);
        let mut result = Self {
            sky: address,
            phase: address + SKY.len() as u64 + u64::from(words[19]) * 16,
            slices: [
                (layer * ELEVATIONS.len() + angle) as u32,
                ELEVATIONS.len() as u32,
            ],
            blend: [hf, sf],
            matrix: p.spectral_to_rgb(),
            solar_spectrum: p.solar_irradiance(),
            ..Self::default()
        };
        let rgb = p.solar_irradiance_rgb();
        let scale = 8. / (0.2627002 * rgb[0] + 0.67799807 * rgb[1] + 0.059301715 * rgb[2]);
        result.settings = [
            horizon.asin(),
            if sun == [0.; 3] || elevation < ELEVATIONS[0] {
                0.
            } else {
                scale
            },
            p.sun_angular_radius().cos(),
            1. / (std::f32::consts::PI * p.sun_angular_radius().sin().powi(2)),
        ];
        let row = |i: usize, k: usize| {
            f32::from_le_bytes(
                MEDIUM[16 * i + 4 * k..16 * i + 4 * k + 4]
                    .try_into()
                    .unwrap(),
            )
        };
        let profile = words[18] as usize;
        let count = words[22] as usize;
        let mut lo = 0;
        let mut hi = count - 1;
        while hi - lo > 1 {
            let mid = (lo + hi) / 2;
            if row(profile + mid * 7, 0) <= h {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let a = profile + 7 * lo;
        let b = profile + 7 * hi;
        let t = (h - row(a, 0)) / (row(b, 0) - row(a, 0));
        let coeff =
            |j: usize| std::array::from_fn(|k| row(a + j, k) + (row(b + j, k) - row(a + j, k)) * t);
        result.extinction = coeff(1);
        result.scattering = std::array::from_fn(|j| coeff(j + 2));
        if mu > horizon && result.settings[1] > 0. {
            // 与 atmosphere_sampling::sun_transmittance 的非线性节点和半纹素约定相同。
            let segments = &words[64..88];
            let seg = (0..5)
                .take_while(|i| h.sqrt() > f32::from_bits(segments[4 * i]))
                .count();
            let height = (h.sqrt() * f32::from_bits(segments[4 * seg + 1])
                + f32::from_bits(segments[4 * seg + 2]))
            .clamp(0., 1.);
            let width = words[15] as usize;
            let x = ((mu - horizon) / (1. - horizon)).clamp(0., 1.).cbrt() * (width - 1) as f32;
            let y = height * (words[14] - 1) as f32;
            let ix = (x as usize).min(width - 2);
            let iy = (y as usize).min(words[14] as usize - 2);
            for k in 0..4 {
                let tau = |i, j| {
                    let o: usize = 8 * (j * width + i) + 2 * k;
                    half::f16::from_le_bytes(TAU[o..o + 2].try_into().unwrap()).to_f32()
                };
                let at = |j| tau(ix, j) + (x - ix as f32) * (tau(ix + 1, j) - tau(ix, j));
                let optical = at(iy) + (y - iy as f32) * (at(iy + 1) - at(iy));
                result.irradiance[k] = scale * p.solar_irradiance()[k] * (-optical).exp();
                for c in 0..3 {
                    result.solar_rgb[c] += result.irradiance[k] * result.matrix[k][c];
                }
            }
        }
        result
    }
}
