//! 发光纹理的 Walker–Vose 表。概率按单位纹素面积计，阈值与反查密度使用同一张表。
use crate::{Atlas, presets::word};
use std::{error::Error, io::Cursor};
type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

fn srgb() -> [f64; 256] {
    std::array::from_fn(|i| {
        let x = i as f64 / 255.;
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    })
}

fn luminance(rgb: u32, lut: &[f64; 256]) -> f64 {
    if rgb >> 24 == 0 {
        return 0.;
    }
    0.2126 * lut[(rgb >> 16 & 255) as usize]
        + 0.7152 * lut[(rgb >> 8 & 255) as usize]
        + 0.0722 * lut[(rgb & 255) as usize]
}

fn table(out: &mut Vec<u32>, rect: [u32; 4], weights: &[f64]) -> u32 {
    let n = weights.len();
    if weights.iter().all(|&w| w == weights[0]) {
        return 0;
    }
    let offset = out.len() as u32;
    let sum: f64 = weights.iter().sum();
    let mut scaled: Vec<_> = weights.iter().map(|w| w * n as f64 / sum).collect();
    out.extend(rect);
    let start = out.len();
    for (i, &v) in scaled.iter().enumerate() {
        out.extend([1f32.to_bits(), i as u32, (v as f32 / n as f32).to_bits()]);
    }
    let (mut small, mut large): (Vec<_>, Vec<_>) = (0..n).partition(|&i| scaled[i] < 1.);
    while !small.is_empty() && !large.is_empty() {
        let s = small.pop().unwrap();
        let l = large.pop().unwrap();
        out[start + 3 * s] = (scaled[s] as f32).to_bits();
        out[start + 3 * s + 1] = l as u32;
        scaled[l] -= 1. - scaled[s];
        if scaled[l] < 1. {
            small.push(l);
        } else {
            large.push(l);
        }
    }
    offset
}

// 按纹理尺寸建立稀疏 sprite 目录。锚点位于空隙或均匀 sprite 时使用均匀面积密度。
fn directory(
    out: &mut Vec<u32>,
    source: usize,
    size: [u32; 2],
    rects: &[([u32; 4], u32)],
) -> Result<()> {
    let align = rects
        .iter()
        .fold(size[0] | size[1], |a, (r, _)| a | r[0] | r[1] | r[2] | r[3]);
    let shift = align.trailing_zeros().min(8);
    let stride = size[0] >> shift;
    let base = out.len();
    out[5 * source..5 * source + 5].copy_from_slice(&[
        size[0],
        size[1],
        shift,
        stride,
        u32::try_from(base)?,
    ]);
    out.resize(base + (stride * (size[1] >> shift)) as usize, 0);
    for &([x, y, w, h], entry) in rects {
        for row in y >> shift..(y + h) >> shift {
            let first = base + (row * stride + (x >> shift)) as usize;
            out[first..first + (w >> shift) as usize].fill(entry);
        }
    }
    Ok(())
}

struct Mask<'a> {
    data: &'a [u8],
    width: u32,
    height: u32,
    period: usize,
    stride: usize,
}
impl<'a> Mask<'a> {
    fn new(data: &'a [u8]) -> Self {
        let w = |i: usize| u32::from_le_bytes(data[i * 4..i * 4 + 4].try_into().unwrap());
        Self {
            data,
            width: w(0),
            height: w(1),
            period: w(2) as usize,
            stride: (w(0) * w(1)) as usize * (1 + usize::from(w(4) != 0)),
        }
    }
    fn value(&self, x: u32, y: u32, size: [u32; 2], tick: usize) -> f64 {
        let p = (y * self.height / size[1] * self.width + x * self.width / size[0]) as usize;
        let at = |frame: usize| {
            self.data[4 * (9 + 3 * self.period + frame * self.stride + p) + 1] as f64 / 255.
        };
        if self.period == 0 {
            return at(0);
        }
        let base = 4 * (9 + 3 * (tick % self.period));
        let v =
            |i: usize| u32::from_le_bytes(self.data[base + i..base + i + 4].try_into().unwrap());
        let a = at(v(0) as usize);
        a + (at(v(4) as usize) - a) * f64::from(f32::from_bits(v(8)))
    }
}

fn capture_weights(
    input: &mut Cursor<&[u8]>,
    size: [u32; 2],
    mask: Option<Mask<'_>>,
    lut: &[f64; 256],
) -> Result<Vec<f64>> {
    let frames = word(input)? as usize;
    let steps = word(input)? as usize;
    let interpolate = word(input)? != 0;
    let n = (size[0] * size[1]) as usize;
    let mut timeline = Vec::new();
    let mut duration = 0usize;
    for _ in 0..steps {
        let f = word(input)? as usize;
        let t = word(input)? as usize;
        if f >= frames || t == 0 {
            return Err("invalid emitter animation step".into());
        }
        duration = duration
            .checked_add(t)
            .ok_or("animation duration overflow")?;
        timeline.push((f, t));
    }
    if frames == 0 {
        return Err("empty emitter sprite".into());
    }
    let bytes = frames
        .checked_mul(n)
        .and_then(|v| v.checked_mul(4))
        .ok_or("sprite size overflow")?;
    let start = input.position() as usize;
    let data = input
        .get_ref()
        .get(start..)
        .and_then(|s| s.get(..bytes))
        .ok_or("truncated emitter pixels")?;
    input.set_position((start + bytes) as u64);
    let lum = |f: usize, i: usize| {
        let k = 4 * (f * n + i);
        luminance(u32::from_le_bytes(data[k..k + 4].try_into().unwrap()), lut)
    };
    let period = mask.as_ref().map_or(0, |m| m.period);
    let mut weights = vec![0.; n];
    if steps == 0 || (period == 0 && !interpolate) {
        for (i, v) in weights.iter_mut().enumerate() {
            let (x, y) = (i as u32 % size[0], i as u32 / size[0]);
            let gain = mask.as_ref().map_or(1., |m| {
                (0..period.max(1))
                    .map(|t| m.value(x, y, size, t))
                    .sum::<f64>()
                    / period.max(1) as f64
            });
            let color = if steps == 0 {
                lum(0, i)
            } else {
                timeline
                    .iter()
                    .map(|&(f, t)| lum(f, i) * t as f64)
                    .sum::<f64>()
                    / duration as f64
            };
            *v = gain * color;
        }
    } else {
        // 若两个时钟周期不同，把 MERS 相位按最大公约数分组，可直接平均联合周期。
        let mut gcd = duration;
        let mut b = period.max(1);
        while b != 0 {
            (gcd, b) = (b, gcd % b);
        }
        let mut phase = 0usize;
        for (j, &(f, t)) in timeline.iter().enumerate() {
            let next = timeline[(j + 1) % steps].0;
            for k in 0..gcd.min(t) {
                let count = 1 + (t - 1 - k) / gcd;
                let blend = if interpolate {
                    (k as f64 + 0.5 * ((count - 1) * gcd) as f64) / t as f64
                } else {
                    0.
                };
                for (i, v) in weights.iter_mut().enumerate() {
                    let color = lum(f, i);
                    let gain = mask.as_ref().map_or(1., |m| {
                        ((phase + k) % gcd..period.max(1))
                            .step_by(gcd)
                            .map(|tick| m.value(i as u32 % size[0], i as u32 / size[0], size, tick))
                            .sum::<f64>()
                            * gcd as f64
                            / period.max(1) as f64
                    });
                    *v += (color + (lum(next, i) - color) * blend) * gain * count as f64;
                }
            }
            phase += t;
        }
    }
    Ok(weights)
}

// 保留实际 RGB sprite 的时间线，不能用 MERS 是否匹配来判断动画。
fn animation_record(input: &Cursor<&[u8]>, out: &mut Vec<u32>) -> Result<u32> {
    let mut input = input.clone();
    let frames = word(&mut input)?;
    let count = word(&mut input)?;
    let interpolated = word(&mut input)? != 0;
    let mut steps = Vec::new();
    let mut period = 0u32;
    for _ in 0..count {
        let frame = word(&mut input)?;
        let duration = word(&mut input)?;
        if frame >= frames || duration == 0 {
            return Err("invalid temporal sprite step".into());
        }
        period = period
            .checked_add(duration)
            .filter(|&p| p <= 1_000_000)
            .ok_or("temporal sprite period overflow")?;
        steps.push((frame, duration));
    }
    if steps.iter().all(|s| s.0 == steps[0].0) {
        return Ok(0);
    }
    let at = u32::try_from(out.len())?;
    out.push(period);
    for (i, &(frame, duration)) in steps.iter().enumerate() {
        let next = steps[(i + 1) % steps.len()].0;
        for tick in 0..duration {
            let blend = if interpolated && frame != next {
                tick as f32 / duration as f32
            } else {
                0.
            };
            out.extend([
                frame,
                if blend > 0. { next } else { frame },
                blend.to_bits(),
            ]);
        }
    }
    Ok(at)
}

pub(super) fn capture_tables(atlas: &Atlas, input: &mut Cursor<&[u8]>) -> Result<Vec<u32>> {
    let lut = srgb();
    let mut out = vec![0; 16];
    let mut temporal = vec![0; 15];
    for source in 0..3 {
        let size = [word(input)?, word(input)?];
        if size.iter().any(|&s| s == 0 || s > 16384)
            || source == 0 && size != atlas.block_size()
            || source == 2 && size != atlas.item_size
        {
            return Err("invalid emitter atlas dimensions".into());
        }
        let count = word(input)?;
        let mut rects = Vec::new();
        let mut animated = Vec::new();
        for _ in 0..count {
            let rect = [word(input)?, word(input)?, word(input)?, word(input)?];
            let [x, y, w, h] = rect;
            if w == 0 || h == 0 || w > size[0] || h > size[1] || x > size[0] - w || y > size[1] - h
            {
                return Err("invalid emitter sprite rectangle".into());
            }
            let animation = animation_record(input, &mut temporal)?;
            if animation != 0 {
                animated.push((rect, animation));
            }
            let mask = atlas.emission_plane(source, x, y).map(Mask::new);
            let weights = capture_weights(input, [w, h], mask, &lut)?;
            let entry = table(&mut out, rect, &weights);
            if entry != 0 {
                rects.push((rect, entry));
            }
        }
        directory(&mut out, source, size, &rects)?;
        directory(&mut temporal, source, size, &animated)?;
    }
    out[15] = u32::try_from(out.len())?;
    out.extend(temporal);
    Ok(out)
}

impl Atlas {
    /// 本资源代的方块、粒子和物品亮度表。旧格式捕获返回空切片。
    pub fn emitter_tables(&self) -> &[u32] {
        &self.light_tables
    }
}

/// 从旧回放保存的静态 RGBA8 图集建立亮度表。能定位的 MERS 动画按完整周期平均。
pub fn snapshot_alias(size: [u32; 2], rgba: &[u8], atlas: Option<&Atlas>) -> Result<Vec<u32>> {
    if size.iter().any(|&v| v == 0 || v > 16384) || rgba.len() != 4 * (size[0] * size[1]) as usize {
        return Err("invalid snapshot atlas".into());
    }
    let lut = srgb();
    let mut out = vec![0; 16];
    let mut rects = Vec::new();
    let sprites = atlas.map_or(&[][..], |a| &a.block_rects[..]);
    let full = [[0, 0, size[0], size[1]]];
    let rects_in = if sprites.is_empty() {
        &full[..]
    } else {
        sprites
    };
    for &r in rects_in {
        let [x, y, w, h] = r;
        let mask = atlas.and_then(|a| a.emission_plane(0, x, y)).map(Mask::new);
        let mut weights = Vec::with_capacity((w * h) as usize);
        for v in 0..h {
            for u in 0..w {
                let i = 4 * ((y + v) * size[0] + x + u) as usize;
                let p = &rgba[i..i + 4];
                let rgb = u32::from_be_bytes([p[3], p[0], p[1], p[2]]);
                let gain = mask.as_ref().map_or(1., |m| {
                    (0..m.period.max(1))
                        .map(|t| m.value(u, v, [w, h], t))
                        .sum::<f64>()
                        / m.period.max(1) as f64
                });
                weights.push(luminance(rgb, &lut) * gain);
            }
        }
        let entry = table(&mut out, r, &weights);
        if entry != 0 {
            rects.push((r, entry));
        }
    }
    directory(&mut out, 0, size, &rects)?;
    Ok(out)
}

/// 返回接在实体皮肤 RGBA8 像素后的单张别名表。首字是表的相对偏移，零指示均匀皮肤。
pub fn skin_alias(size: [u32; 2], rgba: &[u8]) -> Result<Vec<u32>> {
    if size.contains(&0) || rgba.len() as u64 != u64::from(size[0]) * u64::from(size[1]) * 4 {
        return Err("invalid emitter skin".into());
    }
    let lut = srgb();
    let weights: Vec<_> = rgba
        .chunks_exact(4)
        .map(|p| luminance(u32::from_be_bytes([p[3], p[0], p[1], p[2]]), &lut))
        .collect();
    let mut out = vec![0];
    out[0] = table(&mut out, [0, 0, size[0], size[1]], &weights);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn temporal_frames_preserve_holds_interpolation_and_repeated_frames() {
        let record = |words: &[u32]| {
            let bytes: Vec<_> = words.iter().flat_map(|v| v.to_le_bytes()).collect();
            let mut out = vec![0];
            let offset = animation_record(&Cursor::new(bytes.as_slice()), &mut out).unwrap();
            (offset, out)
        };
        assert_eq!(record(&[1, 0, 0]).0, 0);
        assert_eq!(record(&[2, 2, 1, 1, 2, 1, 3]).0, 0);
        let (_, held) = record(&[2, 2, 0, 0, 2, 1, 2]);
        assert_eq!(&held[1..], &[4, 0, 0, 0, 0, 0, 0, 1, 1, 0, 1, 1, 0]);
        let (_, blended) = record(&[2, 2, 1, 0, 2, 1, 2]);
        assert_eq!(&blended[2..5], &[0, 0, 0]);
        assert_eq!(&blended[5..8], &[0, 1, 0.5f32.to_bits()]);
        assert_eq!(&blended[8..11], &[1, 1, 0]);
        assert_eq!(&blended[11..14], &[1, 0, 0.5f32.to_bits()]);
    }

    #[test]
    fn animated_alias_matches_duration_weighted_emission_and_reverse_pmf() {
        // 两帧的白点分别落在左右纹素，第二帧持续三倍时长。
        let bytes: Vec<_> = [
            2u32, 2, 0, 0, 1, 1, 3, 0xffffffff, 0xff000000, 0xff000000, 0xffffffff,
        ]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
        let weights = capture_weights(&mut Cursor::new(&bytes), [2, 1], None, &srgb()).unwrap();
        let mut out = vec![0];
        let offset = table(&mut out, [0, 0, 2, 1], &weights) as usize + 4;
        let mut actual = [0.; 2];
        for i in 0..2 {
            let entry = &out[offset + 3 * i..];
            let probability = f32::from_bits(entry[0]) * 0.5;
            actual[i] += probability;
            actual[entry[1] as usize] += 0.5 - probability;
        }
        for i in 0..2 {
            assert_eq!(actual[i], f32::from_bits(out[offset + 3 * i + 2]));
        }
        assert_eq!(actual, [0.25, 0.75]);
    }
}
