//! 实时和离线导出的原始输入。6³ 邻域按 Y/Z/X 编号，每个原版 section 至多出现一次。
//! 存储字内索引从低位开始且不跨字；局部调色板存注册 ID，全局调色板直接使用索引。
use super::{Mesh, Reader, Result, Snapshot, Terrain, VirtualSection, tint};
use rayon::prelude::*;

pub(super) struct Catalog {
    pub(super) faces: super::face_rules::Rules,
    biomes: super::biome::Catalog,
}
impl Catalog {
    pub(super) fn read(r: &mut Reader, states: &super::state::States) -> Result<Self> {
        let biomes = super::biome::Catalog::read(r)?;
        let faces = super::face_rules::Rules::read(r, states)?;
        Ok(Self { biomes, faces })
    }
}
#[derive(Clone, Copy)]
struct Packed<'a> {
    palette: &'a [u8],
    words: &'a [u8],
    bits: usize,
    per_word: usize,
    mask: u32,
}
impl<'a> Packed<'a> {
    fn read(r: &mut Reader<'a>, count: usize) -> Result<Self> {
        let bits = r.word()? as usize;
        let size = r.word()? as usize;
        if bits > 32 || (bits == 0 && size != 1) || (bits != 0 && size as u64 > 1u64 << bits) {
            return Err("invalid raw palette");
        }
        let palette = r.take(size.checked_mul(4).ok_or("palette overflow")?)?;
        let per_word = if bits == 0 { count } else { 64 / bits };
        let words = if bits == 0 {
            &[][..]
        } else {
            r.take(count.div_ceil(per_word) * 8)?
        };
        Ok(Self {
            palette,
            words,
            bits,
            per_word,
            mask: ((1u64 << bits) - 1) as u32,
        })
    }
    fn id(self, index: usize) -> Result<u32> {
        let local = if self.bits == 0 {
            0
        } else {
            let start = index / self.per_word * 8;
            let word = u64::from_le_bytes(self.words[start..start + 8].try_into().unwrap());
            (word >> ((index % self.per_word) * self.bits)) as u32 & self.mask
        };
        self.resolve(local)
    }
    fn row(self, start: usize, out: &mut [u32]) -> Result<()> {
        if self.bits == 0 {
            out.fill(self.resolve(0)?);
            return Ok(());
        }
        let mut first = start % self.per_word;
        let mut words = self.words[start / self.per_word * 8..].chunks_exact(8);
        let mut rest = out;
        while !rest.is_empty() {
            let mut word = u64::from_le_bytes(
                words
                    .next()
                    .ok_or("truncated packed row")?
                    .try_into()
                    .unwrap(),
            ) >> (first * self.bits);
            let (row, tail) = rest.split_at_mut(rest.len().min(self.per_word - first));
            for id in row {
                *id = self.resolve(word as u32 & self.mask)?;
                word >>= self.bits;
            }
            first = 0;
            rest = tail;
        }
        Ok(())
    }
    fn resolve(self, local: u32) -> Result<u32> {
        if self.palette.is_empty() {
            return Ok(local);
        }
        self.palette
            .chunks_exact(4)
            .nth(local as usize)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
            .ok_or("invalid raw palette index")
    }
}
#[derive(Clone, Copy)]
struct Section<'a> {
    blocks: Packed<'a>,
    biomes: Packed<'a>,
}

struct Neighborhood<'a> {
    sections: [Option<Section<'a>>; 216],
    origin: [i32; 3],
    min: i32,
    max: i32,
    radius: usize,
    leaves: bool,
}
impl Terrain {
    /// 在基准客户端中对照原版读取的邻域、颜色和状态对遮挡掩码。
    #[cfg(feature = "upload-bench")]
    pub fn verify_raw(&self, packet: &[u8], expected: &[u8]) -> Result<()> {
        let mut expect = Reader(expected);
        let slot = expect.word()? as usize;
        if slot >= 64 {
            return Err("invalid reference slot");
        }
        let bytes = packet
            .strip_prefix(&u32::MAX.to_le_bytes())
            .ok_or("missing raw marker")?;
        let (n, _) = Neighborhood::read(bytes, 1 << slot)?;
        let [sx, sy, sz] = [slot & 3, slot >> 4, (slot >> 2) & 3];
        let base = sx + sy * 36 + sz * 6;
        let grid = n.grid(base)?;
        if bytemuck::cast_slice::<u32, u8>(&grid) != expect.take(5832 * 4)? {
            return Err("raw grid mismatch");
        }
        let catalog = self.raw_catalog.as_ref().ok_or("missing raw catalog")?;
        let absolute = std::array::from_fn(|i| (n.origin[i] + [sx, sy, sz][i] as i32) * 16);
        let colors = n.colors(base, absolute, 0x1ffff, &catalog.biomes)?;
        let plane = (16 + 2 * n.radius).pow(2) * 4;
        for layer in 0..17 {
            let i = 2 + if colors[1] >> 31 != 0 {
                0
            } else {
                layer * plane
            };
            if bytemuck::cast_slice::<u32, u8>(&colors[i..i + plane]) != expect.take(plane * 4)? {
                return Err("raw biome color mismatch");
            }
        }
        let pairs: Vec<_> = expect
            .0
            .chunks_exact(12)
            .map(|p| {
                (
                    u32::from_le_bytes(p[..4].try_into().unwrap()),
                    u32::from_le_bytes(p[4..8].try_into().unwrap()),
                )
            })
            .collect();
        while !expect.0.is_empty() {
            let (a, b, mask) = (expect.word()?, expect.word()?, expect.word()?);
            let found = catalog.faces.mask(a, b, n.leaves)?;
            if found != mask {
                eprintln!("face mismatch: {a} {b}, expected {mask}, got {found}");
                return Err("raw face mask mismatch");
            }
        }
        let templates = (0..4096)
            .filter(|&i| {
                let cell = ((1 + (i >> 8)) * 18 + 1 + ((i >> 4) & 15)) * 18 + 1 + (i & 15);
                self.states
                    .get(grid[cell])
                    .is_some_and(|block| block.face_cells.is_some())
            })
            .count();
        println!("prime_template {slot} {templates}");
        let mut fast = n.mesh::<true>(self, slot, &mut [0; 6])?;
        let mut reference = n.mesh::<false>(self, slot, &mut [0; 6])?;
        fast.index_cells();
        reference.index_cells();
        if fast != reference {
            return Err("compiled face cells differ from model path");
        }
        // 原版核对完成后，在同一冻结的输入上重复测量。计时区间内只执行被测计算。
        use std::{hint::black_box, time::Instant};
        for iteration in 0..34 {
            let begin = Instant::now();
            let (n, _) = Neighborhood::read(black_box(bytes), 1 << slot)?;
            let parsed = Instant::now();
            let grid = n.grid(base)?;
            let decoded = Instant::now();
            black_box(n.tint_layers(base, black_box(&grid), catalog));
            let scanned = Instant::now();
            let colors = n.colors(base, absolute, 0x1ffff, &catalog.biomes)?;
            black_box(&colors);
            let colored = Instant::now();
            let mut check = 0;
            for &(a, b) in black_box(&pairs) {
                check ^= catalog.faces.mask(a, b, n.leaves)?;
            }
            black_box(check);
            let end = Instant::now();
            if iteration >= 3 {
                println!(
                    "prime_kernel {} {} {} {} {} {} {}",
                    slot,
                    (parsed - begin).as_nanos(),
                    (decoded - parsed).as_nanos(),
                    (scanned - decoded).as_nanos(),
                    (colored - scanned).as_nanos(),
                    (end - colored).as_nanos(),
                    pairs.len()
                );
            }
        }
        Ok(())
    }
    /// 记录真实槽任务的五个阶段。结果随虚拟 section 返回到渲染线程。
    #[cfg(feature = "upload-bench")]
    pub fn profile_captured(
        &self,
        bytes: &[u8],
        batch: &mut VirtualSection,
        mask: u64,
    ) -> Result<Vec<[u64; 6]>> {
        let mut samples = Vec::new();
        if let Some(bytes) = bytes.strip_prefix(&u32::MAX.to_le_bytes()) {
            self.build_raw(bytes, batch, mask, Some(&mut samples))?;
        } else {
            self.build_captured(bytes, batch, mask)?;
        }
        Ok(samples)
    }
    pub(super) fn build_raw(
        &self,
        bytes: &[u8],
        batch: &mut VirtualSection,
        mask: u64,
        #[cfg(feature = "upload-bench")] mut samples: Option<&mut Vec<[u64; 6]>>,
    ) -> Result<()> {
        let (n, selected) = Neighborhood::read(bytes, mask)?;
        let slots: Vec<_> = (0..64).filter(|s| mask & (1 << s) != 0).collect();
        let build = |slot: usize| {
            #[cfg(feature = "upload-bench")]
            let mut times = [0u64; 6];
            let mesh = if selected & (1 << slot) != 0 {
                n.mesh::<true>(
                    self,
                    slot,
                    #[cfg(feature = "upload-bench")]
                    &mut times,
                )?
            } else {
                Mesh::default()
            };
            #[cfg(feature = "upload-bench")]
            let index = std::time::Instant::now();
            let section = super::virtual_section::Section::from_mesh(mesh);
            #[cfg(feature = "upload-bench")]
            {
                times[0] = slot as u64;
                times[5] = index.elapsed().as_nanos() as u64;
            }
            Ok((
                slot,
                section,
                #[cfg(feature = "upload-bench")]
                times,
            ))
        };
        let built: Vec<_> =
            if let Some(pool) = self.worker_pool().filter(|_| selected.count_ones() > 1) {
                pool.install(|| slots.into_par_iter().map(build).collect::<Result<_>>())?
            } else {
                slots.into_iter().map(build).collect::<Result<_>>()?
            };
        for item in built {
            #[cfg(feature = "upload-bench")]
            let (slot, section, times) = item;
            #[cfg(not(feature = "upload-bench"))]
            let (slot, section) = item;
            batch.sections[slot] = section;
            #[cfg(feature = "upload-bench")]
            if let Some(ref mut out) = samples {
                out.push(times);
            }
        }
        Ok(())
    }
}
impl<'a> Neighborhood<'a> {
    fn read(bytes: &'a [u8], mask: u64) -> Result<(Self, u64)> {
        let mut r = Reader(bytes);
        let mut mask64 =
            || Ok::<_, &'static str>(u64::from(r.word()?) | (u64::from(r.word()?) << 32));
        let selected = mask64()?;
        let empty = mask64()?;
        if selected & empty != 0 || selected | empty != mask {
            return Err("invalid raw slot masks");
        }
        let origin = [r.word()? as i32, r.word()? as i32, r.word()? as i32];
        let min = r.word()? as i32;
        let max = r.word()? as i32;
        let flags = r.word()?;
        if flags > 15 || min > max {
            return Err("invalid raw section settings");
        }
        // 边框、生物群系外扩和绝对方块坐标的所有中间运算须可表示。
        for v in origin.into_iter().chain([min, max]) {
            if !(-134217724..=134217721).contains(&v) {
                return Err("raw section outside coordinate range");
            }
        }
        let mut n = Neighborhood {
            sections: [None; 216],
            origin,
            min,
            max,
            radius: (flags >> 1) as usize,
            leaves: flags & 1 != 0,
        };
        while !r.0.is_empty() {
            let i = r.word()? as usize;
            let elem = n.sections.get_mut(i).ok_or("raw neighbor outside bounds")?;
            if elem.is_some() {
                return Err("duplicate raw neighbor");
            }
            *elem = Some(Section {
                blocks: Packed::read(&mut r, 4096)?,
                biomes: Packed::read(&mut r, 64)?,
            });
        }
        for slot in (0..64).filter(|s| selected & (1 << s) != 0) {
            let sy = origin[1] + (slot >> 4) as i32;
            if sy < min || sy > max {
                return Err("raw slot outside dimension");
            }
            let base = (slot & 3) + 36 * (slot >> 4) + 6 * ((slot >> 2) & 3);
            for dy in 0..3 {
                for dz in 0..3 {
                    let i = base + 36 * dy + 6 * dz;
                    if n.sections[i..i + 3].iter().any(Option::is_none) {
                        return Err("incomplete raw neighborhood");
                    }
                }
            }
        }
        Ok((n, selected))
    }
    fn grid(&self, base: usize) -> Result<Vec<u32>> {
        let mut grid = vec![0u32; 5832];
        for dy in 0..3 {
            for dz in 0..3 {
                for dx in 0..3 {
                    let section = self.sections[base + dy * 36 + dz * 6 + dx]
                        .ok_or("missing raw neighbor")?;
                    let range = |d| match d {
                        0 => (15, 0, 1),
                        1 => (0, 1, 16),
                        _ => (0, 17, 1),
                    };
                    let (ix, x0, nx) = range(dx);
                    let (iy, y0, ny) = range(dy);
                    let (iz, z0, nz) = range(dz);
                    for y in 0..ny {
                        for z in 0..nz {
                            let dst = (y0 + y) * 324 + (z0 + z) * 18 + x0;
                            let src = (iy + y) * 256 + (iz + z) * 16 + ix;
                            section.blocks.row(src, &mut grid[dst..dst + nx])?;
                        }
                    }
                }
            }
        }
        Ok(grid)
    }
    fn mesh<const USE_TEMPLATES: bool>(
        &self,
        t: &Terrain,
        slot: usize,
        #[cfg(feature = "upload-bench")] times: &mut [u64; 6],
    ) -> Result<Mesh> {
        let [sx, sy, sz] = [slot & 3, slot >> 4, (slot >> 2) & 3];
        let base = sx + sy * 36 + sz * 6;
        let absolute = [sx, sy, sz].map(|s| s as i32);
        let absolute = std::array::from_fn(|i| (absolute[i] + self.origin[i]) * 16);
        #[cfg(feature = "upload-bench")]
        let begin = std::time::Instant::now();
        let grid = self.grid(base)?;
        let catalog = t.raw_catalog.as_ref().ok_or("missing raw catalog")?;
        #[cfg(feature = "upload-bench")]
        let decoded = std::time::Instant::now();
        let layers = self.tint_layers(base, &grid, catalog);
        #[cfg(feature = "upload-bench")]
        let scanned = std::time::Instant::now();
        let colors = self.colors(base, absolute, layers, &catalog.biomes)?;
        let biomes = tint::BiomeLayers::read(&mut Reader(bytemuck::cast_slice(&colors)))?;
        #[cfg(feature = "upload-bench")]
        let colored = std::time::Instant::now();
        let mesh = t.section::<USE_TEMPLATES>(
            Snapshot {
                cutout_leaves: self.leaves,
                absolute,
                grid: bytemuck::cast_slice(&grid),
                biomes,
            },
            slot,
            Some(&catalog.faces),
        )?;
        #[cfg(feature = "upload-bench")]
        {
            times[1] = (decoded - begin).as_nanos() as u64;
            times[2] = (scanned - decoded).as_nanos() as u64;
            times[3] = (colored - scanned).as_nanos() as u64;
            times[4] = colored.elapsed().as_nanos() as u64;
        }
        Ok(mesh)
    }
    fn tint_layers(&self, base: usize, grid: &[u32], catalog: &Catalog) -> u32 {
        let needs_tint = |id| catalog.faces.needs_tint(id);
        let center = self.sections[base + 43].unwrap().blocks;
        let possible = center.palette.is_empty()
            || center
                .palette
                .chunks_exact(4)
                .any(|v| needs_tint(u32::from_le_bytes(v.try_into().unwrap())));
        let mut layers = 0;
        if possible {
            for y in 0..16 {
                if (0..16).any(|z| {
                    let i = (y + 1) * 324 + (z + 1) * 18 + 1;
                    grid[i..i + 16].iter().any(|&id| needs_tint(id))
                }) {
                    layers |= 3 << y;
                }
            }
        }
        layers
    }
    fn colors(
        &self,
        base: usize,
        [bx, by, bz]: [i32; 3],
        mut mask: u32,
        catalog: &super::biome::Catalog,
    ) -> Result<Vec<u32>> {
        let radius = self.radius as i32;
        let mut output = vec![self.radius as u32, mask];
        if mask == 0 {
            return Ok(output);
        }
        let mut ids = Vec::new();
        for y in ((by - 3) >> 2)..=((by + 15 - 2) >> 2) + 1 {
            let y = y.clamp(self.min * 4, self.max * 4 + 3);
            for z in ((bz - radius - 2) >> 2)..=((bz + 15 + radius - 2) >> 2) + 1 {
                for x in ((bx - radius - 2) >> 2)..=((bx + 15 + radius - 2) >> 2) + 1 {
                    let dx = (x >> 2) - (bx >> 4) + 1;
                    let dy = (y >> 2) - (by >> 4) + 1;
                    let dz = (z >> 2) - (bz >> 4) + 1;
                    let i = base as i32 + dx + 6 * dz + 36 * dy;
                    let section = self
                        .sections
                        .get(i as usize)
                        .copied()
                        .flatten()
                        .ok_or("missing raw biome neighbor")?;
                    ids.push(
                        section
                            .biomes
                            .id(((y & 3) * 16 + (z & 3) * 4 + (x & 3)) as usize)?,
                    );
                }
            }
        }
        let planes = if ids.iter().all(|id| *id == ids[0]) {
            mask |= 1 << 31;
            1
        } else {
            mask.count_ones() as usize
        };
        output[1] = mask;
        output.resize(2 + planes * (16 + 2 * self.radius).pow(2) * 4, 0);
        catalog.fill([bx, by, bz], radius, mask, &ids, &mut output[2..])?;
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rows_skip_unused_bits_at_word_boundaries() {
        for bits in [1usize, 3, 4, 5, 6, 7, 8, 9, 15, 32] {
            let per = 64 / bits;
            let mask = ((1u64 << bits) - 1) as u32;
            let original: Vec<u32> = (0..4096u32).map(|v| v.wrapping_mul(75499) & mask).collect();
            let mut packet = Vec::from((bits as u32).to_le_bytes());
            packet.extend(0u32.to_le_bytes());
            for group in original.chunks(per) {
                let word = group
                    .iter()
                    .enumerate()
                    .fold(0, |w, (i, &v)| w | (u64::from(v) << (bits * i)));
                packet.extend(word.to_le_bytes());
            }
            let storage = Packed::read(&mut Reader(&packet), 4096).unwrap();
            for start in (1..4080).step_by(13) {
                let mut row = [0; 16];
                storage.row(start, &mut row).unwrap();
                assert_eq!(&row, &original[start..start + 16]);
            }
            assert!(Packed::read(&mut Reader(&packet[..packet.len() - 1]), 4096).is_err());
        }
    }
}
