// 每个纹素记录所有帧中可能出现的阈值判定。动画位用于挑选四态编码。
pub(crate) const CLEAR: u8 = 1;
pub(crate) const SOLID: u8 = 2;
pub(crate) const MIXED: u8 = CLEAR | SOLID;
pub(crate) const ANIMATED: u8 = 4;

pub(crate) struct Atlas {
    pub extent: [u32; 2],
    texels: Vec<u8>,
    pub(crate) sprite_bounds: std::collections::BTreeMap<[u32; 2], u32>,
}

fn area([w, h]: [u32; 2]) -> Result<usize, &'static str> {
    if w == 0 || h == 0 || w > 32768 || h > 32768 {
        return Err("invalid opacity atlas size");
    }
    Ok(w as usize * h as usize)
}

impl Atlas {
    pub fn rgba(extent: [u32; 2], rgba: &[u8]) -> Result<Self, &'static str> {
        if area(extent)?.checked_mul(4) != Some(rgba.len()) {
            return Err("invalid opacity atlas pixels");
        }
        let texels = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| if p[3] >= 128 { SOLID } else { CLEAR })
            .collect();
        Ok(Self {
            extent,
            texels,
            sprite_bounds: Default::default(),
        })
    }

    // 每张 sprite 写出内部矩形及已合并的各帧判定，atlas padding 和未分配位置保持未知。
    pub fn packet(extent: [u32; 2], mut bytes: &[u8]) -> Result<Self, &'static str> {
        let mut texels = vec![MIXED | ANIMATED; area(extent)?];
        let mut sprite_bounds = std::collections::BTreeMap::new();
        while !bytes.is_empty() {
            let (header, tail) = bytes
                .split_at_checked(20)
                .ok_or("truncated opacity sprite")?;
            let [x, y, w, h, info]: [u32; 5] = std::array::from_fn(|i| {
                u32::from_le_bytes(header[i * 4..i * 4 + 4].try_into().unwrap())
            });
            let animated = info & 1;
            if x >= extent[0]
                || y >= extent[1]
                || w == 0
                || h == 0
                || w > extent[0] - x
                || h > extent[1] - y
                || info & 0xff0000fe != 0
                || ((info >> 8) & 255) + ((info >> 16) & 255) > 255
            {
                return Err("invalid opacity sprite rectangle");
            }
            if info >> 8 != 0 {
                sprite_bounds.insert([x | y << 16, (x + w) | (y + h) << 16], info & !1);
            }
            let (states, rest) = tail
                .split_at_checked(w as usize * h as usize)
                .ok_or("truncated opacity texels")?;
            for (row, src) in states.chunks_exact(w as usize).enumerate() {
                let start = (y as usize + row) * extent[0] as usize + x as usize;
                for (dst, &state) in texels[start..start + w as usize].iter_mut().zip(src) {
                    if !(CLEAR..=MIXED).contains(&state) || state == MIXED && animated == 0 {
                        return Err("invalid opacity texel state");
                    }
                    *dst = state | ((animated as u8) * ANIMATED);
                }
            }
            bytes = rest;
        }
        Ok(Self {
            extent,
            texels,
            sprite_bounds,
        })
    }

    pub fn texel(&self, [x, y]: [usize; 2]) -> u8 {
        self.texels[y * self.extent[0] as usize + x]
    }

    pub fn footprint(&self, lo: [i32; 2], hi: [i32; 2]) -> u8 {
        let [w, h] = self.extent.map(|n| n as i32);
        let [x0, y0] = [lo[0].clamp(0, w - 1), lo[1].clamp(0, h - 1)];
        let [x1, y1] = [hi[0].clamp(0, w - 1), hi[1].clamp(0, h - 1)];
        let mut state = 0;
        for y in y0..=y1 {
            let base = (y * w) as usize;
            for t in &self.texels[base + x0 as usize..=base + x1 as usize] {
                state |= *t;
                if state == MIXED | ANIMATED {
                    return state;
                }
            }
        }
        state
    }
}
