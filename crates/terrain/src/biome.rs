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
        let biomes = (0..count)
            .map(|_| Ok([r.word()?, r.word()?, r.word()?, r.word()?, r.word()?]))
            .collect::<Result<_>>()?;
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
        let mut offsets = Vec::new();
        if !uniform {
            offsets.extend((0..ids.len()).map(|i| {
                self.jitter(
                    x0 + (i % side) as i32,
                    y0 + (i / (side * side)) as i32,
                    z0 + (i / side % side) as i32,
                )
            }));
        }
        let mut colors = out.chunks_exact_mut(4);
        for y in -1..16 {
            if mask & (1 << (y + 1)) == 0 {
                continue;
            }
            for z in bz - radius..bz + 16 + radius {
                for x in bx - radius..bx + 16 + radius {
                    let mut best = 0;
                    if !uniform {
                        let [px, py, pz] = [x - 2, by + y - 2, z - 2];
                        let base = ((((py >> 2) - y0) as usize * side + ((pz >> 2) - z0) as usize)
                            * side)
                            + ((px >> 2) - x0) as usize;
                        let mut min = f64::INFINITY;
                        for n in 0..8 {
                            let (dx, dy, dz) = (n >> 2, n >> 1 & 1, n & 1);
                            let i = base + dy * side * side + dz * side + dx;
                            let [jx, jy, jz] = offsets[i];
                            let dist = |p: i32, k: usize, j: f64| {
                                ((p & 3) as f64 / 4. - k as f64 + j).powi(2)
                            };
                            let d = dist(pz, dz, jz) + dist(py, dy, jy) + dist(px, dx, jx);
                            if d < min {
                                min = d;
                                best = i;
                            }
                        }
                    }
                    let biome = self
                        .biomes
                        .get(ids[best] as usize)
                        .ok_or("invalid biome id")?;
                    let pixel = colors.next().ok_or("invalid biome planes")?;
                    pixel.copy_from_slice(&biome[1..]);
                    pixel[0] = match biome[0] {
                        0 => biome[1],
                        1 => self.swamp(x, z),
                        2 => 0xff000000 | (((biome[1] & 16711422) + 2634762) >> 1),
                        _ => return Err("unknown grass modifier"),
                    };
                }
            }
            if uniform {
                break;
            }
        }
        Ok(())
    }
}
