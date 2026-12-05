//! 把当前游戏图集的 sprite 矩形关联到 26.3 预设。GPU 先按图集格子找到矩形，再取对应动画帧。
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
use std::io::{Cursor, Read};

static INDEX: &[(&str, u32)] = include!("../assets/vanilla_pbr/index.in");
static PLANES: &[u8] = include_bytes!("../assets/vanilla_pbr/planes.bin");

pub(super) fn word(input: &mut Cursor<&[u8]>) -> Result<u32> {
    let mut bytes = [0; 4];
    input.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

/// 包含方块与物品两张图集，数据与目录在一次上传中发布。
pub fn material_resources(packet: &[u8]) -> Result<Atlas> {
    let mut input = Cursor::new(packet);
    let mut words = vec![0; 8];
    let mut features_by_preset = std::collections::BTreeMap::new();
    let mut block_rects = Vec::new();
    let mut block_size = [0; 2];
    let mut item_size = [0; 2];
    let mut matched = [0; 2];
    for slot in [1, 4] {
        let (width, height, count) = (word(&mut input)?, word(&mut input)?, word(&mut input)?);
        if width == 0 || height == 0 || width > 16384 || height > 16384 || count > 1_000_000 {
            return Err("invalid preset atlas".into());
        }
        if slot == 1 {
            block_size = [width, height];
        } else {
            item_size = [width, height];
        }
        let mut rectangles = Vec::new();
        let mut boundaries = Vec::new();
        let mut alignment = width | height;
        for _ in 0..count {
            let (x, y, w, h) = (
                word(&mut input)?,
                word(&mut input)?,
                word(&mut input)?,
                word(&mut input)?,
            );
            let n = word(&mut input)? as usize;
            let at = input.position() as usize;
            let id = packet
                .get(at..at.checked_add(n).ok_or("sprite name overflow")?)
                .ok_or("truncated sprite name")?;
            input.set_position((at + n) as u64);
            if w == 0 || h == 0 || w > width || h > height || x > width - w || y > height - h {
                return Err("invalid sprite extent".into());
            }
            if slot == 1 {
                block_rects.push([x, y, w, h]);
            }
            let name = std::str::from_utf8(id)?;
            let sprite = name.trim_end_matches("#optical");
            if slot == 1
                && let Some(block) = sprite.strip_prefix("minecraft:block/")
            {
                let water = matches!(block, "water_still" | "water_flow" | "water_overlay");
                if water || block.ends_with("glass") || block.ends_with("glass_pane_top") {
                    let center = (x + w / 2) | ((y + h / 2) << 16);
                    boundaries.push((x, y, w, h, center | if water { 1 << 31 } else { 1 << 30 }));
                    alignment |= x | y | w | h;
                }
            }
            if let Ok(index) = INDEX.binary_search_by_key(&name, |v| v.0) {
                rectangles.push((x, y, w, h, INDEX[index].1));
                alignment |= x | y | w | h;
            }
        }
        matched[(slot - 1) / 3] = rectangles.len();
        let shift = alignment.trailing_zeros().min(8);
        let stride = width >> shift;
        let grid = words.len();
        words[slot..slot + 3].copy_from_slice(&[u32::try_from(grid)?, stride, shift]);
        words.resize(grid + (stride * (height >> shift)) as usize, 0);
        if slot == 1 && !boundaries.is_empty() {
            let optics = words.len();
            words[7] = u32::try_from(optics)?;
            words.resize(optics + (stride * (height >> shift)) as usize, 0);
            for (x, y, w, h, entry) in boundaries {
                for row in (y >> shift)..((y + h) >> shift) {
                    let start = optics + (row * stride + (x >> shift)) as usize;
                    words[start..start + (w >> shift) as usize].fill(entry);
                }
            }
        }
        for (x, y, w, h, preset) in rectangles {
            let index = u32::try_from(words.len())?;
            // 游戏原版图集与预设逐纹素对应。零标志允许 GPU 略过两次整数除法。
            let at = 4 * preset as usize;
            let size = [w, h].map(u32::to_le_bytes);
            let needs_scale = PLANES[at..at + 4] != size[0] || PLANES[at + 4..at + 8] != size[1];
            words.extend([
                preset,
                x | (y << 16),
                if needs_scale { w | (h << 16) } else { 0 },
                *features_by_preset
                    .entry(preset)
                    .or_insert_with(|| crate::features::preset(&PLANES[at..]))
                    | if needs_scale {
                        crate::features::SCALED
                    } else {
                        0
                    },
            ]);
            for row in (y >> shift)..((y + h) >> shift) {
                let begin = grid + (row * stride + (x >> shift)) as usize;
                words[begin..begin + (w >> shift) as usize].fill(index);
            }
        }
    }

    words[0] = u32::try_from(words.len())?;
    let mut atlas = Atlas {
        directory: words,
        block_size,
        block_rects,
        item_size,
        matched,
        light_tables: Vec::new(),
    };
    if input.position() != packet.len() as u64 {
        if word(&mut input)? != 0x3154494c {
            return Err("invalid emitter texture extension".into());
        }
        atlas.light_tables = crate::emitter_alias::capture_tables(&atlas, &mut input)?;
        if input.position() != packet.len() as u64 {
            return Err("trailing emitter atlas bytes".into());
        }
    }
    Ok(atlas)
}

/// 当前两张游戏图集的空间索引；原版纹理数据由本 crate 共享。
pub struct Atlas {
    matched: [usize; 2],
    pub(super) item_size: [u32; 2],
    pub(super) block_rects: Vec<[u32; 4]>,
    pub(super) light_tables: Vec<u32>,
    directory: Vec<u32>,
    block_size: [u32; 2],
}
impl Atlas {
    /// 两张图集各自关联成功的 sprite 数量。
    pub fn matched(&self) -> [usize; 2] {
        self.matched
    }
    /// 方块图集的实际像素尺寸。
    pub fn block_size(&self) -> [u32; 2] {
        self.block_size
    }
    /// 按着色器的字偏移布局导出目录和静态平面。
    pub fn gpu_words(&self) -> Vec<u32> {
        self.directory
            .iter()
            .copied()
            .chain(
                PLANES
                    .chunks_exact(4)
                    .map(|v| u32::from_le_bytes(v.try_into().unwrap())),
            )
            .collect()
    }
    /// 两端均包含的方块图集像素矩形。未注册区域也计入 Lambert 回退能力。
    pub fn block_features(&self, lo: [i32; 2], hi: [i32; 2]) -> u32 {
        let [base, stride, shift] = self.directory[1..4].try_into().unwrap();
        if (0..2).any(|axis| lo[axis] > hi[axis]) {
            return crate::features::ALL;
        }
        let cell = |p: [i32; 2]| {
            std::array::from_fn::<_, 2, _>(|a| {
                p[a].clamp(0, self.block_size[a] as i32 - 1) as u32 >> shift
            })
        };
        let [x, y] = cell(lo);
        let [end_x, end_y] = cell(hi);
        let mut mask = 0;
        for row in y..=end_y {
            for column in x..=end_x {
                let offset = row * stride + column;
                let entry = self.directory[(base + offset) as usize];
                let optics = self.directory[7];
                mask |= if optics != 0 && self.directory[(optics + offset) as usize] != 0 {
                    crate::features::DIELECTRIC
                } else {
                    crate::features::NON_DIELECTRIC
                };
                mask |= if entry == 0 {
                    crate::features::FALLBACK
                } else {
                    self.directory[entry as usize + 3]
                };
            }
        }
        mask
    }
    /// 同一静态 MERS 平面覆盖整个固定矩形时，返回图集坐标的地址偏置与行跨度。
    /// 零跨度表示须按实际纹素查目录，包括跨越相邻 sprite 的矩形。
    pub fn direct_plane(&self, a: u32, c: u32) -> [u32; 2] {
        use crate::features::{ANIMATED, AUX, MASK_EMISSION, SCALED};
        let [x, y] = [(a & 65535).min(c & 65535), (a >> 16).min(c >> 16)];
        let [right, bottom] = [(a & 65535).max(c & 65535), (a >> 16).max(c >> 16)];
        if x >= right || y >= bottom || right > self.block_size[0] || bottom > self.block_size[1] {
            return [0; 2];
        }
        let [grid, stride, shift] = self.directory[1..4].try_into().unwrap();
        let at = |u: u32, v: u32| (grid + (u >> shift) + stride * (v >> shift)) as usize;
        let entry = self.directory[at(x, y)];
        if entry == 0 {
            return [0; 2];
        }
        let entry_flags = self.directory[entry as usize + 3];
        if entry_flags & (ANIMATED | AUX | MASK_EMISSION | SCALED) != 0 {
            return [0; 2];
        }
        for row in (y >> shift)..=((bottom - 1) >> shift) {
            let first = (grid + row * stride + (x >> shift)) as usize;
            let end = (grid + row * stride + ((right - 1) >> shift)) as usize;
            if self.directory[first..=end]
                .iter()
                .any(|&item| item != entry)
            {
                return [0; 2];
            }
        }
        let preset = self.directory[entry as usize];
        let origin = self.directory[entry as usize + 1];
        let pos = 4 * preset as usize;
        let width = u32::from_le_bytes(PLANES[pos..pos + 4].try_into().unwrap());
        // GPU 用 u32 加回图集绝对坐标，两端都按模 2^32 计算。
        let bias = (self.directory[0] + preset + 9)
            .wrapping_sub((origin >> 16) * width + (origin & 65535));
        [bias, width]
    }
    /// 浮点 UV 插值可能在整纹素边界两侧舍入。普通模型保守纳入边界邻格。
    pub fn quad_features(&self, uv: [[f32; 2]; 4]) -> u32 {
        let bounds = [0, 1].map(|axis| {
            let pixels = uv.map(|p| p[axis] * self.block_size[axis] as f32);
            let lo = pixels.into_iter().fold(f32::INFINITY, f32::min);
            let hi = pixels.into_iter().fold(f32::NEG_INFINITY, f32::max);
            let pad = 8. * f32::EPSILON * pixels.into_iter().map(f32::abs).fold(1., f32::max);
            [(lo - pad).floor() as i32, (hi + pad).floor() as i32]
        });
        self.block_features(bounds.map(|b| b[0]), bounds.map(|b| b[1]))
    }
    pub(super) fn emission_plane(&self, source: usize, x: u32, y: u32) -> Option<&[u8]> {
        let slot = match source {
            0 => 1,
            2 => 4,
            _ => return None,
        };
        let [grid, stride, shift] = self.directory[slot..slot + 3].try_into().unwrap();
        let entry = *self
            .directory
            .get((grid + (y >> shift) * stride + (x >> shift)) as usize)?;
        if entry == 0 {
            return None;
        }
        let pos = self.directory[entry as usize + 1];
        if pos != (x | y << 16) {
            return None;
        }
        let plane = &PLANES[4 * self.directory[entry as usize] as usize..];
        (plane[12] != 0).then_some(plane)
    }

    /// 资源代初始化时查询物品四边形覆盖的 sprite 发光上界；source 为方块 0 或物品 2。
    /// 包括整个动画周期，只用于保守灯光提案，实际着色仍读取当前纹素与动画帧。
    pub fn quad_emission(&self, source: u32, uv: [[f32; 2]; 4]) -> f32 {
        let (slot, size) = match source {
            0 => (1, self.block_size),
            2 => (4, self.item_size),
            _ => return 0.,
        };
        let [base, stride, shift] = self.directory[slot..slot + 3].try_into().unwrap();
        let bounds = [0, 1].map(|axis| {
            let v = uv.map(|v| v[axis] * size[axis] as f32);
            let lo = v.into_iter().fold(f32::INFINITY, f32::min).floor().max(0.) as u32;
            let hi = v
                .into_iter()
                .fold(f32::NEG_INFINITY, f32::max)
                .ceil()
                .max(1.) as u32
                - 1;
            [
                lo.min(size[axis] - 1) >> shift,
                hi.min(size[axis] - 1) >> shift,
            ]
        });
        let mut gain = 0_f32;
        for y in bounds[1][0]..=bounds[1][1] {
            for x in bounds[0][0]..=bounds[0][1] {
                let index = self.directory[(base + y * stride + x) as usize] as usize;
                if index != 0 {
                    let byte = (self.directory[index] as usize + 3) * 4;
                    gain = gain.max(f32::from(PLANES[byte]) / 255.);
                }
            }
        }
        gain
    }

    /// 当前 sprite 的全动画周期发光上界，用于建立灯光树的提案。
    pub fn block_emission(&self, pixel: [u32; 2]) -> f32 {
        let [base, stride, shift] = self.directory[1..4].try_into().unwrap();
        let [x, y] =
            std::array::from_fn(|axis| pixel[axis].min(self.block_size[axis] - 1) >> shift);
        let index = self.directory[(base + y * stride + x) as usize] as usize;
        if index == 0 {
            return 0.;
        }
        let byte = (self.directory[index] as usize + 3) * 4;
        f32::from(PLANES[byte]) / 255.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn item_quad_light_bounds_use_the_item_atlas_and_include_masked_emission() {
        let name = b"minecraft:item/blaze_rod";
        let mut packet = Vec::new();
        for v in [1_u32, 1, 0, 32, 16, 1, 16, 0, 16, 16, name.len() as u32] {
            packet.extend(v.to_le_bytes());
        }
        packet.extend(name);
        let atlas = material_resources(&packet).unwrap();
        let item = [[0.5, 0.], [1., 0.], [1., 1.], [0.5, 1.]];
        assert!(atlas.quad_emission(2, item) > 0.);
        assert_eq!(atlas.quad_emission(0, item), 0.);
        assert_eq!(
            atlas.quad_emission(2, [[0., 0.], [0.49, 0.], [0.49, 1.], [0., 1.]]),
            0.
        );
    }
    #[test]
    fn directory_and_animation_records_stay_in_bounds() {
        assert_eq!(INDEX.len(), 1841);
        assert!(INDEX.windows(2).all(|p| p[0].0 < p[1].0));
        let words: Vec<_> = PLANES
            .chunks_exact(4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
            .collect();
        for &(id, start) in INDEX {
            let p = &words[start as usize..];
            let area = (p[0] * p[1]) as usize;
            assert!(area > 0 && p[3] <= 255 && p[4] <= 1 && p[5] <= p[4], "{id}");
            let period = p[2] as usize;
            let mut max_frame = 0;
            for tick in p[9..9 + 3 * period].chunks_exact(3) {
                assert!((0.0..1.0).contains(&f32::from_bits(tick[2])), "{id}");
                max_frame = max_frame.max(tick[0]).max(tick[1]);
            }
            assert!(
                9 + 3 * period + (max_frame as usize + 1) * area * (1 + p[4] as usize) <= p.len(),
                "{id}"
            );
        }
    }
    #[test]
    fn direct_plane_uses_the_atlas_origin_and_rejects_mixed_rectangles() {
        let name = b"minecraft:block/blackstone";
        let mut packet = Vec::new();
        for value in [64u32, 32, 3] {
            packet.extend(value.to_le_bytes());
        }
        for (x, w) in [(16u32, 16), (32, 16), (48, 8)] {
            for value in [x, 16, w, 16, name.len() as u32] {
                packet.extend(value.to_le_bytes());
            }
            packet.extend(name);
        }
        for value in [1u32, 1, 0] {
            packet.extend(value.to_le_bytes());
        }
        let atlas = material_resources(&packet).unwrap();
        let preset = INDEX
            .iter()
            .find(|(id, _)| id.as_bytes() == name)
            .unwrap()
            .1;
        let expected = atlas.directory[0] + preset + 9;
        let pack = |x: u32, y: u32| (y << 16) | x;
        for x in [16, 32] {
            let [base, stride] = atlas.direct_plane(pack(x + 16, 32), pack(x, 16));
            assert_eq!(stride, 16);
            for dy in [0, 15] {
                for dx in [0, 15] {
                    assert_eq!(
                        base.wrapping_add((x + dx) + (16 + dy) * stride),
                        expected + dx + 16 * dy
                    );
                }
            }
        }
        for (a, c) in [
            (pack(15, 16), pack(17, 32)),
            (pack(16, 16), pack(33, 32)),
            (pack(48, 16), pack(56, 32)),
            (0, 0),
            (0, pack(65, 16)),
        ] {
            assert_eq!(atlas.direct_plane(a, c), [0; 2]);
        }
    }
    #[test]
    fn invalid_or_truncated_packets_are_rejected() {
        assert!(material_resources(&[]).is_err());
        assert!(material_resources(&[0; 24]).is_err());
        let mut empty = [1u32, 1, 0, 1, 1, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        assert_eq!(
            material_resources(&empty).unwrap().block_emission([0, 0]),
            0.
        );
        empty.push(0);
        assert!(material_resources(&empty).is_err());
    }
}
