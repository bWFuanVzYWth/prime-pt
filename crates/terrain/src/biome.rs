//! Minecraft 26.3 BiomeManager 的 quart 选择和 BiomeSpecialEffects 的坐标相关草色。
use super::{Reader, Result};

pub(super) struct Catalog {
    seed: u64,
    offset: [f64; 2],
    perm: [u8; 256],
    // 第一个字为草色修饰器，其后依次为草、叶、干叶、水。
    biomes: Vec<[u32; 5]>,
}
impl Catalog {
    pub(super) fn read(r: &mut Reader) -> Result<Self> {
        let seed = u64::from_le_bytes(r.take(8)?.try_into().unwrap());
        let offset = [r.double()?, r.double()?];
        let perm = r.take(256)?.try_into().unwrap();
        let count = r.word()? as usize;
        let mut biomes: Vec<[u32; 5]> = (0..count)
            .map(|_| Ok([r.word()?, r.word()?, r.word()?, r.word()?, r.word()?]))
            .collect::<Result<_>>()?;
        for biome in &mut biomes {
            match biome[0] {
                0 | 1 => {}
                2 => {
                    biome[1] = 0xff000000 | (((biome[1] & 16711422) + 2634762) >> 1);
                    biome[0] = 0;
                }
                _ => return Err("unknown grass modifier"),
            }
        }
        Ok(Self {
            seed,
            offset,
            perm,
            biomes,
        })
    }
    // 26.3 SimplexNoise.get(x,z)，梯度、置换和偏移与资源代一致。
    fn swamp(&self, x: i32, z: i32) -> u32 {
        let x = x as f64 * 0.0225 + self.offset[0];
        let z = z as f64 * 0.0225 + self.offset[1];
        let f = (3f64.sqrt() - 1.) * 0.5;
        let g = (3. - 3f64.sqrt()) / 6.;
        let skew = (x + z) * f;
        let i = (x + skew).floor() as i32;
        let j = (z + skew).floor() as i32;
        let unskew = (i + j) as f64 * g;
        let a = x - (i as f64 - unskew);
        let b = z - (j as f64 - unskew);
        let (di, dj) = if a > b { (1, 0) } else { (0, 1) };
        let p = |index: i32| self.perm[(index & 255) as usize] as i32;
        let corner = |dx: i32, dz: i32, u: f64, v: f64| {
            let t = 0.5 - u * u - v * v;
            if t < 0. {
                return 0.;
            }
            let grad = match p(i + dx + p(j + dz)) % 12 {
                0 => u + v,
                1 => -u + v,
                2 => u - v,
                3 => -u - v,
                4 | 6 => u,
                5 | 7 => -u,
                8 | 10 => v,
                _ => -v,
            };
            let t2 = t * t;
            t2 * t2 * grad
        };
        let value = (70.
            * (corner(0, 0, a, b)
                + corner(di, dj, a - di as f64 + g, b - dj as f64 + g)
                + corner(1, 1, a - 1. + 2. * g, b - 1. + 2. * g))) as f32;
        if f64::from(value) < -0.1 {
            (-11766212i32) as u32
        } else {
            (-9801671i32) as u32
        }
    }
    // 原版 BiomeManager 的扰动只依赖 quart 坐标，一个槽内只为每个候选计算一次。
    fn jitter(&self, x: i32, y: i32, z: i32) -> [f64; 3] {
        fn next(s: u64, k: u64) -> u64 {
            s.wrapping_mul(
                s.wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407),
            )
            .wrapping_add(k)
        }
        let mut s = self.seed;
        for k in [x, y, z, x, y, z] {
            s = next(s, k as u64);
        }
        std::array::from_fn(|_| {
            let value = (((s >> 24) & 1023) as f64 / 1024. - 0.5) * 0.9;
            s = next(s, self.seed);
            value
        })
    }
    pub(super) fn fill(
        &self,
        [bx, by, bz]: [i32; 3],
        radius: i32,
        mask: u32,
        ids: &[u32],
        out: &mut [u32],
    ) -> Result<()> {
        let x0 = (bx - radius - 2) >> 2;
        let z0 = (bz - radius - 2) >> 2;
        let y0 = (by - 3) >> 2;
        let side = (((bx + 15 + radius - 2) >> 2) + 2 - x0) as usize;
        let uniform = mask >> 31 != 0;
        let width = (16 + radius * 2) as usize;
        let lookup = |id: u32| self.biomes.get(id as usize).ok_or("invalid biome id");
        let pixels = out.as_chunks_mut::<4>().0;
        if uniform {
            let biome = lookup(ids[0])?;
            pixels.fill(biome[1..].try_into().unwrap());
            if biome[0] == 1 {
                for (i, pixel) in pixels.iter_mut().enumerate() {
                    pixel[0] = self.swamp(
                        bx - radius + (i % width) as i32,
                        bz - radius + (i / width) as i32,
                    );
                }
            }
            return Ok(());
        }
        let candidates: Vec<_> = ids
            .iter()
            .enumerate()
            .map(|(i, &id)| {
                let offset = self.jitter(
                    x0 + (i % side) as i32,
                    y0 + (i / (side * side)) as i32,
                    z0 + (i / side % side) as i32,
                );
                Ok((offset, lookup(id)?))
            })
            .collect::<Result<_>>()?;
        let mut rows = pixels.chunks_exact_mut(width);
        let mut swamp_colors = Vec::new();
        for y in -1..16 {
            if mask & (1 << (y + 1)) == 0 {
                continue;
            }
            let py = by + y - 2;
            for iz in 0..width {
                let z = bz - radius + iz as i32;
                let pz = z - 2;
                let row = rows.next().ok_or("invalid biome planes")?;
                let row_base =
                    (((py >> 2) - y0) as usize * side + ((pz >> 2) - z0) as usize) * side;
                // 同一 quart 中的四个 X 共享八个候选及 Y/Z 距离。
                let mut col = 0;
                while col < width {
                    let px = bx - radius + col as i32 - 2;
                    let base = row_base + ((px >> 2) - x0) as usize;
                    let first = (px & 3) as usize;
                    let count = (4 - first).min(width - col);
                    let mut nearest = [f64::INFINITY; 4];
                    let mut best = [base; 4];
                    for n in 0..8 {
                        let (dx, dy, dz) = (n >> 2, n >> 1 & 1, n & 1);
                        let i = base + dy * side * side + dz * side + dx;
                        let [jx, jy, jz] = candidates[i].0;
                        let yz = ((pz & 3) as f64 * 0.25 - dz as f64 + jz).powi(2)
                            + ((py & 3) as f64 * 0.25 - dy as f64 + jy).powi(2);
                        for k in 0..4 {
                            let d = yz + (k as f64 * 0.25 - dx as f64 + jx).powi(2);
                            if d < nearest[k] {
                                nearest[k] = d;
                                best[k] = i;
                            }
                        }
                    }
                    for k in 0..count {
                        let biome = candidates[best[first + k]].1;
                        let pixel = &mut row[col + k];
                        *pixel = biome[1..].try_into().unwrap();
                        if biome[0] == 1 {
                            if swamp_colors.is_empty() {
                                swamp_colors.resize(width * width, 0);
                            }
                            let cached = &mut swamp_colors[iz * width + col + k];
                            if *cached == 0 {
                                *cached = self.swamp(bx - radius + (col + k) as i32, z);
                            }
                            pixel[0] = *cached;
                        }
                    }
                    col += count;
                }
            }
        }
        Ok(())
    }
}
