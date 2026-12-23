use super::{Mesh, ModelQuad, Part, model::Model};
use laser_engine::rectangle_decomposition::optimal::{QuadLeaf64, SparseOptimalScratch64};
use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU16,
};
use voxel_surface::{DecodeKey, UvRule};

/// 正向面沿循环轴 (u,v) 展开，反向面交换两轴，以保留原三角形绕序。
fn axes(dir: u8) -> [usize; 3] {
    let n = usize::from(dir / 2);
    let a = (n + 1) % 3;
    let b = (n + 2) % 3;
    if dir & 1 == 0 { [n, a, b] } else { [n, b, a] }
}

#[derive(Clone, Copy)]
pub(super) struct Face {
    dir: u8,
    depth: f32,
    // 规范角点顺序 00,10,11,01。首字指出源三角形使用哪条对角线。
    pub(super) uv: [u32; 9],
}
impl Face {
    const BOUNDARY_DIR: [u8; 6] = [3, 2, 5, 4, 1, 0];
    // Minecraft 的面序是 -Y,+Y,-Z,+Z,-X,+X；矩形按 X,Y,Z 正向在前。
    pub(super) fn on_boundary(self, face: u32) -> bool {
        face < 6 && self.dir == Self::BOUNDARY_DIR[face as usize] && self.depth == (face & 1) as f32
    }

    pub(super) fn read(points: &[[f32; 5]; 4]) -> Option<Self> {
        for dir in 0..6 {
            let [n, u, v] = axes(dir);
            let depth = points[0][n];
            if !depth.is_finite() || !points.iter().all(|p| p[n] == depth) {
                continue;
            }
            let mut corners = [0; 4];
            for (i, p) in points.iter().enumerate() {
                corners[i] = match (p[u], p[v]) {
                    (0., 0.) => 0,
                    (1., 0.) => 1,
                    (1., 1.) => 2,
                    (0., 1.) => 3,
                    _ => return None,
                };
            }
            if !(1..4).all(|i| corners[i] == (corners[0] + i) % 4) {
                continue;
            }
            let mut uv = [0; 9];
            uv[0] = (corners[0] & 1) as u32;
            for (p, c) in points.iter().zip(corners) {
                uv[1 + 2 * c] = p[3].to_bits();
                uv[2 + 2 * c] = p[4].to_bits();
            }
            return Some(Self { dir, depth, uv });
        }
        None
    }
}

// 模型选择与 UV 投影在资源加载时编码。矩形描述保存世界原点和规则偏移。
#[derive(Default)]
pub(super) struct Rules {
    pub(super) atlas_size: [u32; 2],
    tile_maps: Vec<[Option<SquareMaps>; 2]>,
    keys: BTreeMap<Vec<u32>, u32>,
    words: Vec<Vec<u32>>,
}
type SquareMaps = [mc_opacity::Coverage; mc_opacity::MAX_REPEAT.ilog2() as usize + 1];

impl super::Terrain {
    /// 只为资源代可达的 UV、材质与几何组合建表，同时保留动态模板和未知组合的解码记录。
    pub fn material_keys(
        &self,
        atlas: Option<&voxel_material::Atlas>,
    ) -> super::Result<Vec<DecodeKey>> {
        let rules = self
            .rules
            .words
            .iter()
            .map(|words| {
                UvRule::analyze(words, atlas)
                    .map(|(shape, _, mask)| (shape, mask))
                    .ok_or("invalid catalog UV rule")
            })
            .collect::<super::Result<Vec<_>>>()?;
        let ordinary = atlas.map(|atlas| {
            self.parts
                .iter()
                .map(|part| {
                    part.quads
                        .iter()
                        .map(|q| {
                            if q.tile.is_none() {
                                atlas.quad_features(q.points.map(|p| [p[3], p[4]]))
                            } else {
                                0
                            }
                        })
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        });
        let mut keys = BTreeSet::from([DecodeKey::BLOCK]);
        let mut ids = Vec::new();
        let mut layers = Vec::new();
        for block in self.states.values() {
            if block.fluid.kind != 0 {
                // 水平面可用像素对齐的静止纹理，也可随流向旋转或使用亚像素 sprite。
                keys.insert(DecodeKey::tiled(UvRule::RECTANGLE, None));
                keys.insert(DecodeKey::tiled(UvRule::QUAD, None));
                if let Some(atlas) = atlas {
                    for &[u, v, s, t] in &block.fluid.sprites {
                        let size = atlas.block_size();
                        let lo = [(u * size[0] as f32) as i32, (v * size[1] as f32) as i32];
                        let hi = [
                            ((s * size[0] as f32).ceil() as i32 - 1).max(lo[0]),
                            ((t * size[1] as f32).ceil() as i32 - 1).max(lo[1]),
                        ];
                        let mask = atlas.block_features(lo, hi);
                        for shape in [UvRule::RECTANGLE, UvRule::QUAD] {
                            keys.insert(DecodeKey::tiled(shape, None).with_material(
                                mask,
                                false,
                                block.emission != 0,
                            ));
                        }
                        for mask in [mask, atlas.quad_features([[u, v], [u, t], [s, t], [s, v]])] {
                            keys.insert(DecodeKey::BLOCK.with_material(
                                mask,
                                false,
                                block.emission != 0,
                            ));
                        }
                    }
                }
            }
            layers.clear();
            ids.clear();
            block.model.all_parts(&mut ids);
            ids.sort_unstable();
            ids.dedup();
            for &id in &ids {
                let part = self.parts.get(id as usize).ok_or("unknown model part")?;
                let selected = block.rules.get(&id);
                for (i, q) in part.quads.iter().enumerate() {
                    let native = block.emission.max(q.emission) != 0;
                    let Some(face) = q.tile else {
                        if let Some(ordinary) = &ordinary {
                            keys.insert(DecodeKey::BLOCK.with_material(
                                ordinary[id as usize][i],
                                block.thin,
                                native,
                            ));
                        }
                        continue;
                    };
                    let (shape, mask) = rules[selected.map_or(q.rule, |r| r[i]) as usize];
                    if atlas.is_some() {
                        keys.insert(
                            DecodeKey::tiled(shape, None).with_material(mask, block.thin, native),
                        );
                        let (fixed, mask) = rules[q.rule as usize];
                        keys.insert(
                            DecodeKey::tiled(fixed, None).with_material(mask, block.thin, native),
                        );
                    }
                    keys.insert(DecodeKey::tiled(shape, None));
                    if block.wire || block.grass_overlay {
                        layers.push((id, face, shape, mask, native, q.is_overlay(block)));
                    } else if (block.force_cutout || q.flags & 1 != 0)
                        && self.rules.has_flat_tile(q.rule)
                    {
                        keys.insert(DecodeKey::tiled(UvRule::RECTANGLE, None));
                    }
                }
            }
            // 遮挡和模型抽签在建网时决定。只配对同一状态、方向及可重合平面的候选层。
            // 合层时未配对的贴层可作为后续贴层的底面。
            for (i, &(top_part, top, detail, top_mask, top_native, overlay)) in
                layers.iter().enumerate()
            {
                if !overlay {
                    continue;
                }
                for (j, &(base_part, base, shape, base_mask, base_native, _)) in
                    layers.iter().enumerate()
                {
                    let key = DecodeKey::tiled(shape, Some(detail));
                    if top.dir == base.dir
                        && (top.depth - base.depth).abs() <= (64.0 + top.depth.abs()) * f32::EPSILON
                        && (top_part == base_part && i != j
                            || block.model.can_select_pair(top_part, base_part))
                    {
                        keys.insert(key);
                        if atlas.is_some() {
                            keys.insert(key.with_material(
                                top_mask | base_mask,
                                block.thin,
                                top_native || base_native,
                            ));
                        }
                    }
                }
            }
        }
        Ok(keys.into_iter().collect())
    }
}

impl Rules {
    pub(super) fn set_alpha_bounds(&mut self, catalog: &mc_opacity::Catalog) {
        for rule in &mut self.words {
            if let [0, mapping, a, c] = rule.as_mut_slice() {
                *mapping = (*mapping & 7) | catalog.rectangle_alpha_bounds(*a, *c);
            }
        }
    }

    pub(super) fn has_flat_tile(&self, rule: u32) -> bool {
        let words = &self.words[rule as usize];
        words[0] == 0 && words[1] & 2 != 0
    }

    pub(super) fn prepare_tile(
        &mut self,
        rule: u32,
        face: Face,
        single_sided: bool,
        catalog: &mut mc_opacity::Catalog,
        limits: [u32; 2],
    ) {
        if !self.has_flat_tile(rule) {
            return;
        }
        self.tile_maps
            .resize_with(self.words.len(), Default::default);
        let entry = &mut self.tile_maps[rule as usize][usize::from(single_sided)];
        if entry.is_none() {
            let uv = std::array::from_fn(|i| {
                std::array::from_fn(|a| f32::from_bits(face.uv[1 + 2 * i + a]))
            });
            *entry = Some(std::array::from_fn(|level| {
                catalog.prepare(uv, 1 << level, single_sided, limits)
            }));
        }
    }

    fn intern(&mut self, words: Vec<u32>) -> u32 {
        if let Some(id) = self.keys.get(&words) {
            return *id;
        }
        let id = self.words.len() as u32;
        self.keys.insert(words.clone(), id);
        self.words.push(words);
        id
    }
    pub(super) fn fixed(&mut self, face: Face) -> u32 {
        self.intern(self.leaf(face.uv))
    }
    /// 每个选中部件按自己的面顺序索引。不同 sprite 即使共享模型规则，也在 Cell 的键中分开。
    pub(super) fn prepare(&mut self, model: &Model, parts: &[Part]) -> BTreeMap<u32, Vec<u32>> {
        let mut result = BTreeMap::new();
        if !model.needs_seed() {
            return result;
        }
        let mut ids = Vec::new();
        model.all_parts(&mut ids);
        ids.sort_unstable();
        ids.dedup();
        for id in ids {
            let Some(part) = parts.get(id as usize) else {
                continue;
            };
            let rules = part
                .quads
                .iter()
                .enumerate()
                .map(|(i, q)| {
                    let Some(face) = q.tile else { return 0 };
                    let rank = part.quads[..i]
                        .iter()
                        .filter(|other| compatible(q, other))
                        .count();
                    let words = self
                        .recipe(model, parts, q, rank, id)
                        .unwrap_or_else(|| self.leaf(face.uv));
                    self.intern(words)
                })
                .collect();
            result.insert(id, rules);
        }
        result
    }

    // 每个规则叶只计算一次局部纹素坐标与夹取边界。和 GPU 一样，先减 sprite
    // 原点再插值，以免图集偏移的浮点精度改变贴层的纹素边界。
    fn leaf(&self, uv: [u32; 9]) -> Vec<u32> {
        let pixels: [[f32; 2]; 4] = std::array::from_fn(|i| {
            std::array::from_fn(|axis| {
                f32::from_bits(uv[1 + 2 * i + axis]) * self.atlas_size[axis] as f32
            })
        });
        let [a, b, c, d] = pixels;
        // 原版常见 sprite 是像素对齐的轴向矩形，只需两个对角点及轴交换位。
        let aligned = (0..2).all(|i| {
            a[i] != c[i]
                && [a[i], c[i]].iter().all(|v| {
                    v.fract() == 0.
                        && (0.0..=self.atlas_size[i].min(u16::MAX.into()) as f32).contains(v)
                })
        });
        let swapped = b == [a[0], c[1]] && d == [c[0], a[1]];
        if aligned && (swapped || (b == [c[0], a[1]] && d == [a[0], c[1]])) {
            let pack = |p: [f32; 2]| p[0] as u32 | ((p[1] as u32) << 16);
            return vec![0, uv[0] | 2 | (u32::from(swapped) << 2), pack(a), pack(c)];
        }

        let mut words = vec![0; 14];
        words[1] = uv[0];
        for (axis, size) in self.atlas_size.into_iter().enumerate() {
            let coords = pixels.map(|p| p[axis]);
            let lo = coords.into_iter().fold(f32::INFINITY, f32::min).floor();
            let hi = coords.into_iter().fold(f32::NEG_INFINITY, f32::max).ceil() as i32;
            words[2 + axis] = lo as i32 as u32;
            words[4 + axis] = hi.saturating_sub(1).max(lo as i32).min(size as i32 - 1) as u32;
            for (i, coord) in coords.into_iter().enumerate() {
                words[6 + 2 * i + axis] = (coord - lo).to_bits();
            }
        }
        words
    }

    fn recipe(
        &self,
        model: &Model,
        parts: &[Part],
        q: &ModelQuad,
        rank: usize,
        source: u32,
    ) -> Option<Vec<u32>> {
        // 同步归约来源标记与配方，避免回退选择时重复展开相同子树。
        model
            .fold(|m, children: &mut [(bool, Option<Vec<u32>>)]| {
                let found =
                    matches!(m,Model::Part(id) if *id==source) || children.iter().any(|c| c.0);
                let words = (|| match m {
                    Model::Empty => None,
                    Model::Part(id) => Some(
                        self.leaf(
                            parts
                                .get(*id as usize)?
                                .quads
                                .iter()
                                .filter(|other| compatible(q, other))
                                .nth(rank)?
                                .tile?
                                .uv,
                        ),
                    ),
                    Model::Multipart(_) => {
                        let i = children
                            .iter()
                            .position(|c| c.0)
                            .or_else(|| children.iter().position(|c| c.1.is_some()))?;
                        let mut words = children[i].1.take()?;
                        if words[0] != 0 {
                            words.insert(0, 2)
                        }
                        Some(words)
                    }
                    Model::Weighted { total, entries } => {
                        let mut branches = children.iter().filter_map(|c| c.1.as_ref());
                        let first = branches.next()?;
                        if first[0] == 0 && branches.all(|b| b == first) {
                            return Some(first.clone());
                        }
                        let mut words = vec![1, *total];
                        words.resize(2 + 2 * entries.len(), 0);
                        for (i, ((end, _), (_, branch))) in
                            entries.iter().zip(children.iter()).enumerate()
                        {
                            words[2 + 2 * i] = *end;
                            words[3 + 2 * i] = words.len() as u32;
                            words.extend(branch.as_ref().unwrap_or(first));
                        }
                        Some(words)
                    }
                })();
                (found, words)
            })
            .1
    }
}

fn compatible(a: &ModelQuad, b: &ModelQuad) -> bool {
    a.sprite == b.sprite
        && a.emission == b.emission
        && a.tint == b.tint
        && a.flags == b.flags
        && a.tile
            .zip(b.tile)
            .is_some_and(|(a, b)| a.dir == b.dir && a.depth == b.depth)
}

// 最高位标识 section 局部的流体 UV，发布时按批次统一编号。
pub(super) const FLUID: u32 = 1 << 31;
pub(super) const OVERLAY: u32 = 1 << 27;
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub(super) struct Cell {
    pub(super) emission: u8,
    // v6 按槽另存变长整数列，旧快照保持原几何。参与相等性和排序，不能跨介质合面。
    #[serde(skip)]
    pub(super) light_medium: u32,
    rule: u32,
    detail: Option<(u32, [u32; 2], u32)>,
    sprite: [u32; 2],
    rgb_flags: u32,
    dir: u8,
    plane: u32,
    seed_layer: i32,
    seed_delta: [i32; 3],
    xy: [u8; 2],
}
impl Cell {
    // 两个可合并格子的 dir 和 seed_layer 必须相等。切分法向层不切割切向平面。
    fn band(&self) -> usize {
        usize::from(self.dir) * 4 + self.seed_layer.clamp(0, 63) as usize / 16
    }

    pub(super) fn with_emission(mut self, level: u8) -> Self {
        self.emission = level;
        self
    }
}

// 旧导出没有邻域状态。只在同一发布单位内恢复唯一成对的反向透明格子。
// 必须在矩形合并前处理，长方形有可能仅局部与另一种玻璃接触。
pub(super) fn restore_contacts(batch: &mut super::VirtualSection) {
    let mut faces = Vec::new();
    for section in &mut batch.sections {
        let super::virtual_section::Section::Geometry(mesh) = section else {
            continue;
        };
        for cell in &mut mesh.cells {
            if cell.rgb_flags & (1 << 28) == 0 || cell.rule & FLUID != 0 {
                continue;
            }
            let mut xy = cell.xy;
            if cell.dir & 1 != 0 {
                xy.swap(0, 1);
            }
            faces.push((
                (cell.dir / 2, cell.plane, xy),
                cell.dir,
                &mut cell.rgb_flags,
            ));
        }
    }
    faces.sort_unstable_by_key(|f| f.0);
    for pair in faces.chunk_by_mut(|a, b| a.0 == b.0) {
        if let [a, b] = pair
            && a.1 != b.1
        {
            *a.2 |= 1 << 25;
            *b.2 |= 1 << 25;
        }
    }
}
/// 只有每个模型分支在六个剔除方向生成完全相同的格子时，才能共用此模板。
pub(super) struct FaceCells([Cell; 6]);
impl FaceCells {
    pub(super) fn compile(block: &super::state::Block, parts: &[super::Part]) -> Option<Box<Self>> {
        if block.horizontal != 0.
            || block.vertical != 0.
            || block.force_cutout
            || block.wire
            || block.grass_overlay
            || block.thin
            || block.leaves
        {
            return None;
        }
        fn variant(
            model: &Model,
            block: &super::state::Block,
            parts: &[super::Part],
        ) -> Option<[Cell; 6]> {
            model.fold(|model, variants: &mut [Option<[Cell; 6]>]| match model {
                Model::Weighted { .. } => {
                    let first = variants.first().copied()??;
                    variants.iter().all(|v| *v == Some(first)).then_some(first)
                }
                Model::Part(id) => {
                    let part = parts.get(*id as usize)?;
                    if part.quads.len() != 6 {
                        return None;
                    }
                    let rules = block.rules.get(id);
                    let mut faces = [None; 6];
                    let mut directions = 0;
                    for (i, q) in part.quads.iter().enumerate() {
                        let tile = q.tile?;
                        if q.face >= 6
                            || directions & (1 << tile.dir) != 0
                            || q.tint != u32::MAX
                            || q.flags & 17 != 0
                        {
                            return None;
                        }
                        directions |= 1 << tile.dir;
                        let rule = rules.map_or(q.rule, |r| r[i]);
                        let cell = tile
                            .cell(
                                [0.; 3],
                                rule,
                                q.sprite,
                                0xffffff | q.flags << 24,
                                block.seed_delta,
                            )?
                            .with_emission(block.emission.max(q.emission));
                        if faces[q.face as usize].replace(cell).is_some() {
                            return None;
                        }
                    }
                    Some(faces.map(Option::unwrap))
                }
                _ => None,
            })
        }
        Some(Box::new(Self(variant(&block.model, block, parts)?)))
    }
    pub(super) fn emit(&self, origin: [f32; 3], mask: u32, media: [u32; 6], out: &mut Vec<Cell>) {
        let mut visible = mask & 63;
        while visible != 0 {
            let face = visible.trailing_zeros() as usize;
            visible &= visible - 1;
            let mut cell = self.0[face];
            if media[face] != 0
                && cell.dir == Face::BOUNDARY_DIR[face]
                && f32::from_bits(cell.plane) == (face & 1) as f32
            {
                cell.light_medium = media[face];
            }
            let [n, u, v] = axes(cell.dir);
            cell.plane = (origin[n] + f32::from_bits(cell.plane)).to_bits();
            cell.seed_layer = origin[n] as i32;
            cell.xy = [origin[u] as u8, origin[v] as u8];
            out.push(cell);
        }
    }
}
impl Face {
    pub(super) fn cell(
        self,
        origin: [f32; 3],
        rule: u32,
        sprite: [u32; 2],
        rgb_flags: u32,
        delta: [i32; 3],
    ) -> Option<Cell> {
        let [n, u, v] = axes(self.dir);
        if ![u, v]
            .into_iter()
            .all(|a| origin[a].fract() == 0. && (0.0..64.0).contains(&origin[a]))
        {
            return None;
        }
        Some(Cell {
            light_medium: 0,
            emission: 0,
            detail: None,
            rule,
            sprite,
            rgb_flags,
            dir: self.dir,
            plane: (origin[n] + self.depth).to_bits(),
            seed_layer: origin[n].floor() as i32,
            seed_delta: delta,
            xy: [origin[u] as u8, origin[v] as u8],
        })
    }
}
// 旧 Prime surfaces::overlay 的两种确定层序。只合成同一格、同一有向平面的唯一底面。
pub(super) fn combine_layers(cells: &mut Vec<Cell>, start: usize) {
    let mut i = start;
    while i < cells.len() {
        let top = cells[i];
        if top.rgb_flags & OVERLAY != 0 {
            cells[i].rgb_flags &= !OVERLAY;
            let mut bases = (start..cells.len()).filter(|&j| {
                let base = cells[j];
                i != j
                    && base.rgb_flags & OVERLAY == 0
                    && base.detail.is_none()
                    && base.dir == top.dir
                    && base.plane == top.plane
                    && base.xy == top.xy
            });
            if let Some(j) = bases.next()
                && bases.next().is_none()
            {
                // 高字节为贴层亮度覆写，零表示两层相同，1..16 编码原版等级 0..15。
                let light = if top.emission == cells[j].emission {
                    0
                } else {
                    u32::from(top.emission) + 1
                };
                cells[j].detail = Some((
                    top.rule,
                    top.sprite,
                    (top.rgb_flags & 0xffffff) | light << 24,
                ));
                cells.swap_remove(i);
                continue;
            }
        }
        i += 1;
    }
}
pub(super) const BAND_COUNT: usize = 24;

impl Mesh {
    // 旧导出中仅强制镂空的模型可能同时携带两种互斥的覆盖标志。
    pub(super) fn restore_cutout(&mut self) {
        for flags in self
            .colors
            .iter_mut()
            .chain(self.cells.iter_mut().map(|c| &mut c.rgb_flags))
        {
            if *flags & (1 << 24) != 0 {
                *flags &= !(1 << 28);
            }
        }
    }

    pub(super) fn index_cells(&mut self) {
        if self.cells.is_sorted_by_key(Cell::band) {
            return;
        }
        // band 只有 24 种。保留每个 band 内的原始顺序，保证旧网格的增量比较与序列化一致。
        let mut offsets = [0usize; BAND_COUNT];
        for cell in &self.cells {
            offsets[cell.band()] += 1;
        }
        let mut next = 0;
        for offset in &mut offsets {
            let count = *offset;
            *offset = next;
            next += count;
        }
        for cell in self.cells.clone() {
            let offset = &mut offsets[cell.band()];
            self.cells[*offset] = cell;
            *offset += 1;
        }
    }

    pub(super) fn band_cells(&self, band: usize) -> &[Cell] {
        let first = self.cells.partition_point(|c| c.band() < band);
        let rest = &self.cells[first..];
        &rest[..rest.partition_point(|c| c.band() == band)]
    }

    pub(super) fn same_band(&self, other: &Mesh, band: usize) -> bool {
        let cells = self.band_cells(band);
        cells == other.band_cells(band)
            && (self.fluid_uv == other.fluid_uv || !cells.iter().any(|c| c.rule & FLUID != 0))
    }
}

/// 一个发布者在各法向层段间分配独立暂存，每次只打包一个虚拟区块。
#[derive(Default)]
pub struct RectanglePacker {
    /// 最近一次各层并行矩形合并的墙钟时间。
    #[cfg(feature = "upload-bench")]
    pub merge_time: std::time::Duration,
    /// 各个非空层段的收集、排序与矩形生成时间。
    #[cfg(feature = "upload-bench")]
    pub band_times: Vec<[u64; 3]>,
    pub(super) scratch: Option<BandScratch>,
}

pub(super) struct BandScratch {
    #[cfg(feature = "upload-bench")]
    pub(super) timings: [u64; 3],
    scratch: Box<SparseOptimalScratch64>,
    cells: Vec<Cell>,
    leaves: Vec<QuadLeaf64>,
}
impl Default for BandScratch {
    fn default() -> Self {
        Self {
            #[cfg(feature = "upload-bench")]
            timings: [0; 3],
            scratch: Box::new(SparseOptimalScratch64::new()),
            cells: Vec::new(),
            leaves: Vec::new(),
        }
    }
}
impl BandScratch {
    pub(super) fn merge<'a>(
        &mut self,
        meshes: impl Iterator<Item = (&'a Mesh, &'a [Cell])> + Clone,
        rules: &Rules,
        world: [i32; 3],
        out: &mut Mesh,
    ) -> Vec<u32> {
        #[cfg(feature = "upload-bench")]
        let start = std::time::Instant::now();
        self.cells.clear();
        let mut fluid: Vec<_> = meshes
            .clone()
            .filter(|(m, _)| !m.fluid_uv.is_empty())
            .flat_map(|(m, cells)| {
                cells
                    .iter()
                    .filter(|c| c.rule & FLUID != 0)
                    .map(|c| m.fluid_uv[(c.rule & !FLUID) as usize])
            })
            .collect();
        fluid.sort_unstable();
        fluid.dedup();
        self.cells
            .reserve(meshes.clone().map(|(_, cells)| cells.len()).sum());
        for (mesh, cells) in meshes {
            if mesh.fluid_uv.is_empty() {
                self.cells.extend_from_slice(cells);
                continue;
            }
            self.cells.extend(cells.iter().copied().map(|mut c| {
                if c.rule & FLUID != 0 {
                    let uv = &mesh.fluid_uv[(c.rule & !FLUID) as usize];
                    c.rule = FLUID | fluid.binary_search(uv).unwrap() as u32;
                }
                c
            }));
        }
        #[cfg(feature = "upload-bench")]
        let collected = std::time::Instant::now();
        self.cells.sort_unstable();
        #[cfg(feature = "upload-bench")]
        let sorted = std::time::Instant::now();
        let mut extra = Vec::new();
        let mut last = None;
        let mut address = 0;
        for group in self.cells.chunk_by(|a, b| Cell { xy: b.xy, ..*a } == *b) {
            let cell = group[0];
            let key = (cell.rule, cell.detail);
            if last != Some(key) {
                last = Some(key);
                address = extra.len() as u32;
                if let Some((top, _, rgb)) = cell.detail {
                    let overlay = &rules.words[top as usize];
                    extra.extend([2 + overlay.len() as u32, rgb]);
                    extra.extend(overlay);
                }
                if cell.rule & FLUID != 0 {
                    extra.extend(rules.leaf(fluid[(cell.rule & !FLUID) as usize]));
                } else {
                    extra.extend_from_slice(&rules.words[cell.rule as usize]);
                }
            }
            if cell.rgb_flags & (1 << 24) != 0
                && cell.detail.is_none()
                && let Some(maps) = rules
                    .tile_maps
                    .get(cell.rule as usize)
                    .and_then(|pair| pair[((cell.rgb_flags >> 25) & 1) as usize].as_ref())
                && maps
                    .iter()
                    .any(|m| m.indices != [mc_opacity::UNKNOWN; 2] || m.exact)
            {
                cover_squares(group, |x, y, side| {
                    let mut face = cell;
                    let map = maps[side.ilog2() as usize];
                    let (flags, indices) =
                        super::opacity::surface_coverage(face.rgb_flags >> 24, Some(map));
                    face.rgb_flags = (face.rgb_flags & 0xffffff) | flags << 24;
                    if indices != [super::opacity::plain_index(flags); 2] {
                        out.opacity.push((out.positions.len(), indices));
                    }
                    emit_rectangle(out, face, world, address, [x, x + side], [y, y + side]);
                });
                continue;
            }
            if group.len() == 1 {
                let [x, y] = cell.xy;
                emit_rectangle(out, cell, world, address, [x, x + 1], [y, y + 1]);
                continue;
            }
            self.leaves.clear();
            for &c in group {
                if self.leaves.last().is_some_and(|p| [p.u, p.v] == c.xy) {
                    continue;
                }
                self.leaves.push(QuadLeaf64 {
                    u: c.xy[0],
                    v: c.xy[1],
                    lod: 0,
                    value: NonZeroU16::MIN,
                });
            }
            let rects = self
                .scratch
                .decompose_borrowed(&self.leaves)
                .expect("unique unit cells within 64x64");
            for r in rects {
                emit_rectangle(
                    out,
                    cell,
                    world,
                    address,
                    [r.x.start, r.x.end],
                    [r.y.start, r.y.end],
                );
            }
        }
        #[cfg(feature = "upload-bench")]
        {
            self.timings = [
                (collected - start).as_nanos() as u64,
                (sorted - collected).as_nanos() as u64,
                sorted.elapsed().as_nanos() as u64,
            ];
        }
        extra
    }
}

// 每次取当前第一格能容纳的最大模板。64 行位集同时处理空洞和重复的候选面。
fn cover_squares(group: &[Cell], mut emit: impl FnMut(u8, u8, u8)) {
    let mut rows = [0u64; 64];
    for cell in group {
        let [x, y] = cell.xy;
        rows[y as usize] |= 1u64 << x;
    }
    for y in 0..64 {
        while rows[y] != 0 {
            let x = rows[y].trailing_zeros();
            let mut side = mc_opacity::MAX_REPEAT as usize;
            loop {
                if y + side <= 64 && x as usize + side <= 64 {
                    let mask = ((1u64 << side) - 1) << x;
                    if rows[y..y + side].iter().all(|r| r & mask == mask) {
                        for row in &mut rows[y..y + side] {
                            *row &= !mask;
                        }
                        break;
                    }
                }
                side /= 2;
            }
            emit(x as u8, y as u8, side as u8);
        }
    }
}

fn emit_rectangle(
    out: &mut Mesh,
    cell: Cell,
    world: [i32; 3],
    address: u32,
    x: [u8; 2],
    y: [u8; 2],
) {
    let [n, u, v] = axes(cell.dir);
    let vertex = |x: u8, y: u8| {
        let mut p = [0.; 3];
        p[n] = f32::from_bits(cell.plane);
        p[u] = x.into();
        p[v] = y.into();
        p
    };

    out.positions.push([
        vertex(x[0], y[0]),
        vertex(x[1], y[0]),
        vertex(x[1], y[1]),
        vertex(x[0], y[1]),
    ]);
    out.emission.push(cell.emission);
    out.colors
        .push(cell.rgb_flags | (1 << 26) | if cell.detail.is_some() { OVERLAY } else { 0 });
    let mut seed = std::array::from_fn::<_, 3, _>(|i| world[i].wrapping_add(cell.seed_delta[i]));
    seed[n] += cell.seed_layer;
    seed[u] += i32::from(x[0]);
    seed[v] += i32::from(y[0]);
    let record = [
        address,
        u32::from(x[1] - x[0]),
        u32::from(y[1] - y[0]),
        u as u32 | (cell.light_medium << 2),
        v as u32,
        seed[0] as u32,
        seed[1] as u32,
        seed[2] as u32,
    ];
    out.uv.push(bytemuck::cast(record));
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_glass_contacts_split_before_merging() {
        let tile = |dir, x, y| Cell {
            light_medium: 0,
            emission: 0,
            rule: 0,
            detail: None,
            sprite: [0; 2],
            rgb_flags: 1 << 28,
            dir,
            plane: 16f32.to_bits(),
            seed_layer: 16 - i32::from(dir & 1 == 0),
            seed_delta: [0; 3],
            xy: [x, y],
        };
        let mut batch = crate::VirtualSection::default();
        let mut mesh = Mesh::default();
        mesh.cells.extend([tile(0, 7, 8), tile(0, 7, 9)]);
        batch.replace(0, mesh);
        let mut mesh = Mesh::default();
        mesh.cells.push(tile(1, 8, 7));
        batch.replace(1, mesh);
        restore_contacts(&mut batch);
        let singles = |i: usize| {
            let crate::virtual_section::Section::Geometry(mesh) = &batch.sections[i] else {
                unreachable!()
            };
            mesh.cells
                .iter()
                .map(|c| c.rgb_flags & (1 << 25) != 0)
                .collect::<Vec<_>>()
        };
        assert_eq!(singles(0), [true, false]);
        assert_eq!(singles(1), [true]);
    }

    #[test]
    #[ignore = "requires an exported vanilla terrain catalog"]
    fn vanilla_pane_contacts_and_wire_coverage() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../output/virtual-sections/采葛LLYSH终/catalog.bin");
        let mut terrain = crate::Terrain::default();
        terrain.enable_pbr();
        terrain
            .apply(
                &std::fs::read(path).unwrap(),
                &mut crate::VirtualSection::default(),
                0,
            )
            .unwrap();
        let build = |lower: u32, upper: u32| {
            let mut grid = vec![0u32; 18 * 18 * 18];
            grid[343] = lower;
            grid[343 + 324] = upper;
            let mut layers = [0u8; 4104];
            layers[4..8].copy_from_slice(&0x80000006u32.to_le_bytes());
            let snapshot = crate::Snapshot {
                cutout_leaves: true,
                absolute: [0; 3],
                grid: bytemuck::cast_slice(&grid),
                biomes: crate::tint::BiomeLayers::read(&mut crate::Reader(&layers)).unwrap(),
            };
            let mesh = terrain
                .section::<true>(snapshot, 0, terrain.raw_catalog.as_ref().map(|c| &c.faces))
                .unwrap();
            let mut batch = crate::VirtualSection::default();
            batch.replace(0, mesh);
            batch.pack_over(None, &terrain, &mut crate::RectanglePacker::default())
        };
        let mut nested = 0;
        for (id, _) in terrain
            .states
            .values()
            .enumerate()
            .filter(|(_, b)| b.nested)
        {
            let (quads, words, ..) = build(id as u32, 0);
            assert_eq!(quads.len(), 18);
            assert_eq!(
                words[1..=18]
                    .iter()
                    .filter(|&&v| v & (1 << 25) != 0)
                    .count(),
                12
            );
            let (stack, ..) = build(id as u32, id as u32);
            assert!(!stack.iter().any(|q| q.iter().all(|v| v[1] == 1.)));
            nested += 1;
        }
        assert_eq!(nested, 2);
        let mut panes = terrain.states.values().enumerate().filter_map(|(id, b)| {
            if !b.glass_pane || b.fluid.kind != 0 {
                return None;
            }
            let cap = b
                .fixed_parts
                .as_ref()?
                .iter()
                .flat_map(|&i| &terrain.parts[i as usize].quads)
                .find(|q| q.boundary() == Some((1, 1)))?;
            Some((id as u32, cap.sprite))
        });
        let (first, sprite) = panes.next().unwrap();
        let (other, _) = panes.find(|(_, s)| *s != sprite).unwrap();
        let registry = &terrain.raw_catalog.as_ref().unwrap().faces;
        let changed = terrain
            .states
            .values()
            .enumerate()
            .find(|(i, b)| {
                b.glass_pane
                    && b.fluid.kind == 0
                    && registry.same_block(first, *i as u32)
                    && b.fixed_parts != terrain.states.get(first).unwrap().fixed_parts
            })
            .unwrap()
            .0 as u32;
        let covers_core = |q: &[[f32; 3]; 4]| {
            q.iter().all(|p| p[1] == 1.)
                && [0, 2]
                    .into_iter()
                    .all(|k| q[0][k].min(q[2][k]) < 0.5 && q[0][k].max(q[2][k]) > 0.5)
        };
        for upper in [first, changed, other] {
            let (quads, words, ..) = build(first, upper);
            let caps: Vec<_> = quads
                .iter()
                .enumerate()
                .filter(|(_, q)| q.iter().all(|p| p[1] == 1.))
                .map(|(i, _)| (words[i + 1] >> 24) & 19)
                .collect();
            if upper == first {
                assert!(caps.is_empty());
            } else if upper == changed {
                // 不同连接状态仅保留未接上的臂，板芯处无界面。
                assert!(
                    !caps.is_empty() && caps.iter().all(|&f| f == 16),
                    "{caps:?}"
                );
                assert!(!quads.iter().any(covers_core));
            } else {
                assert!(
                    caps.len() >= 2 && caps.len() % 2 == 0 && caps.iter().all(|&f| f == 18),
                    "{caps:?}"
                );
            }
        }
        let full = terrain
            .states
            .values()
            .position(|b| b.glass && !b.nested)
            .unwrap() as u32;
        for (lower, upper) in [(full, first), (first, full)] {
            let (quads, words, ..) = build(lower, upper);
            let mut area = [0.; 3];
            for (i, q) in quads
                .iter()
                .enumerate()
                .filter(|(_, q)| q.iter().all(|p| p[1] == 1.))
            {
                let [a, b, _, d] = *q;
                let signed = (b[2] - a[2]) * (d[0] - a[0]) - (b[0] - a[0]) * (d[2] - a[2]);
                let side = if words[1 + i] & (1 << 25) == 0 {
                    2
                } else {
                    usize::from(signed > 0.)
                };
                area[side] += signed.abs();
            }
            assert!(area[0] > 0.);
            assert_eq!(area[0], area[1]);
            assert_eq!(area[0] + area[2], 1.);
        }
        // 玻璃截面和水面应无重叠地铺满一格。所有浸水侧壁都有一片反向的水界面。
        let wet = terrain.states.values().position(|b| b.wet_pane).unwrap();
        let (quads, words, ..) = build(wet as u32, 0);
        let mut area = 0.;
        let mut interfaces = 0;
        for (i, q) in quads.iter().enumerate() {
            if q[0][1] > 0. && q.iter().all(|p| p[1] == q[0][1]) {
                area += ((q[2][0] - q[0][0]) * (q[2][2] - q[0][2])).abs();
            }
            if words[i + 1] & (1 << 25) != 0 {
                let mut other = *q;
                other.reverse();
                assert!(quads.contains(&other));
                interfaces += 1;
            }
        }
        assert_eq!(area, 1.);
        assert!(interfaces >= 8);
        // 同款同形的玻璃板即使一侧含水，板芯仍连续。允许水自身的底面存在。
        let dry = terrain
            .states
            .values()
            .enumerate()
            .find(|(id, b)| {
                b.glass_pane
                    && b.fluid.kind == 0
                    && registry.same_block(wet as u32, *id as u32)
                    && b.fixed_parts == terrain.states.get(wet as u32).unwrap().fixed_parts
            })
            .unwrap()
            .0 as u32;
        for (lower, upper) in [(dry, wet as u32), (wet as u32, dry)] {
            let (quads, ..) = build(lower, upper);
            assert!(!quads.iter().any(covers_core));
        }
        let wire = terrain.states.values().position(|b| b.wire).unwrap();
        let (quads, words, ..) = build(wire as u32, 0);
        assert!(!quads.is_empty());
        assert!(words[1..=quads.len()].iter().all(|f| (f >> 24) & 17 == 1));
    }

    #[test]
    #[ignore = "requires an exported vanilla terrain catalog"]
    fn glass_contacts_across_virtual_sections() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../output/virtual-sections/采葛LLYSH终/catalog.bin");
        let mut terrain = crate::Terrain::default();
        terrain.enable_pbr();
        terrain
            .apply(
                &std::fs::read(path).unwrap(),
                &mut crate::VirtualSection::default(),
                0,
            )
            .unwrap();
        let glass: Vec<_> = terrain
            .states
            .values()
            .enumerate()
            .filter_map(|(id, b)| b.glass.then_some(id as u32))
            .collect();
        assert!(glass.len() >= 16, "glass states: {glass:?}");
        // 灯位于虚拟 section 边界，另一端在正 X 邻区。模板和普通建网都必须
        // 在合面前区分紧贴玻璃和暴露于空气的发光面。
        let lamp = terrain
            .states
            .values()
            .position(|b| b.emission > 0 && b.face_cells.is_some())
            .unwrap() as u32;
        let mut grid = vec![0u32; 18 * 18 * 18];
        grid[342 + 16] = lamp;
        grid[342 + 17] = glass[2];
        let sample = || crate::Snapshot {
            cutout_leaves: true,
            absolute: [48, 0, 0],
            grid: bytemuck::cast_slice(&grid),
            biomes: crate::tint::BiomeLayers::read(&mut crate::Reader(&[0; 8])).unwrap(),
        };
        let rules = terrain.raw_catalog.as_ref().map(|c| &c.faces);
        let expected = terrain
            .states
            .get(glass[2])
            .unwrap()
            .light_media
            .as_ref()
            .unwrap()[5];
        assert_ne!(expected, 0);
        for mesh in [
            terrain.section::<true>(sample(), 3, rules).unwrap(),
            terrain.section::<false>(sample(), 3, rules).unwrap(),
        ] {
            let contacts: Vec<_> = mesh
                .cells
                .iter()
                .filter(|c| c.light_medium != 0)
                .map(|c| (c.dir, c.light_medium))
                .collect();
            assert_eq!(contacts, [(0, expected)]);
        }
        let (a, b) = (glass[2], glass[3]);
        for (x, other, slot, left, right) in [
            (16, 17, 3, a, b),
            (1, 0, 0, b, a),
            (16, 17, 3, a, a),
            (1, 0, 0, a, a),
        ] {
            let mut grid = vec![0u32; 18 * 18 * 18];
            grid[342 + x] = left;
            grid[342 + other] = right;
            let snapshot = crate::Snapshot {
                cutout_leaves: true,
                absolute: [if slot == 3 { 48 } else { 64 }, 0, 0],
                grid: bytemuck::cast_slice(&grid),
                biomes: crate::tint::BiomeLayers::read(&mut crate::Reader(&[0; 8])).unwrap(),
            };
            let mesh = terrain
                .section::<true>(
                    snapshot,
                    slot,
                    terrain.raw_catalog.as_ref().map(|c| &c.faces),
                )
                .unwrap();
            if left == right {
                assert_eq!(mesh.cells.len(), 5);
                assert!(mesh.cells.iter().all(|c| c.rgb_flags & (1 << 25) == 0));
                continue;
            }
            assert_eq!(mesh.cells.len(), 6);
            let single: Vec<_> = mesh
                .cells
                .iter()
                .filter(|c| c.rgb_flags & (1 << 25) != 0)
                .collect();
            assert_eq!(single.len(), 1);
            assert_eq!(single[0].dir, u8::from(slot == 0));
        }
    }

    fn quad(depth: f32, rotation: usize, sprite: u32) -> ModelQuad {
        let corners = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]];
        let points = std::array::from_fn(|i| {
            let [x, y] = corners[i];
            let [u, v] = corners[(i + rotation) % 4];
            [x, y, depth, u, v]
        });
        ModelQuad {
            emission: 0,
            face: 6,
            tint: u32::MAX,
            flags: 1,
            points,
            sprite: [sprite, 0],
            tile: Face::read(&points),
            rule: 0,
        }
    }

    #[test]
    fn duplicate_caps_must_match_uv_and_have_a_sided_replacement() {
        let make = |rotation| {
            let mut front = quad(1., 0, 1);
            let mut other = quad(0.9999375, rotation, 1);
            front.flags = 4 << 5;
            other.flags = front.flags | 2;
            for q in [&mut front, &mut other] {
                q.tile = None;
                for point in &mut q.points {
                    point[0] *= 0.5;
                }
            }
            vec![front, other]
        };
        for rotation in [0, 1] {
            let mut q = make(rotation);
            crate::interface::remove_extra_caps(&mut q);
            assert_eq!(q.len(), 1 + rotation);
            assert_eq!(q.last().unwrap().points[0][2], 0.9999375);
        }
    }

    #[test]
    fn pane_caps_require_matching_footprints_and_opposite_winding() {
        let mut front = quad(1., 0, 1);
        let mut back = quad(0., 1, 2);
        front.flags = 16 | (4 << 5);
        back.flags = 16 | (3 << 5);
        assert_eq!(front.boundary(), Some((3, 2)));
        assert!(back.boundary() != Some((2, 2)));
        back.points.reverse();
        assert!(back.boundary() == Some((2, 2)));
        back.points[0][0] += 0.0625;
        assert!(back.boundary() != Some((2, 2)));
        front.points[0][2] -= 0.00001;
        assert!(front.boundary().is_none());
    }

    #[test]
    fn inset_full_faces_merge_across_section_and_rotation_but_stop_at_sprite() {
        let parts = (0..3)
            .map(|i| Part::new(vec![quad(0.1, i, u32::from(i == 2))]))
            .collect::<Vec<_>>();
        let model = Model::Weighted {
            total: 4,
            entries: vec![
                (1, Model::Part(0)),
                (3, Model::Part(1)),
                (4, Model::Part(2)),
            ],
        };
        let mut rules = Rules {
            atlas_size: [16, 16],
            ..Default::default()
        };
        let ids = rules.prepare(&model, &parts);
        assert_eq!(ids[&0], ids[&1]);
        let mut meshes = [Mesh::default(), Mesh::default()];
        for (i, part) in parts.iter().enumerate() {
            let q = &part.quads[0];
            let cell = q
                .tile
                .unwrap()
                .cell(
                    [15. + i as f32, 0., 0.],
                    ids[&(i as u32)][0],
                    q.sprite,
                    0xffffff,
                    [0; 3],
                )
                .unwrap();
            meshes[usize::from(i != 0)].cells.push(cell);
        }
        let mut out = Mesh::default();
        let words = BandScratch::default().merge(
            meshes.iter().map(|m| (m, m.cells.as_slice())),
            &rules,
            [-64, 0, 0],
            &mut out,
        );
        assert_eq!(out.positions.len(), 2);
        let i = out.positions.iter().position(|p| p[0][0] == 15.).unwrap();
        assert_eq!(out.positions[i][2], [17., 1., 0.1]);
        let record: [u32; 8] = bytemuck::cast(out.uv[i]);
        assert_eq!(record[1..3], [2, 1]);
        assert_eq!(record[5] as i32, -49);
        let node = &words[record[0] as usize..];
        assert_eq!(node[..2], [1, 4]);
        assert_eq!(
            &node[node[3] as usize..][..4],
            &rules.leaf(parts[0].quads[0].tile.unwrap().uv)
        );
        assert_eq!(
            &node[node[5] as usize..][..4],
            &rules.leaf(parts[1].quads[0].tile.unwrap().uv)
        );
    }

    #[test]
    fn partial_band_update_matches_rebuild_after_rejection_and_transfer() {
        use crate::{Terrain, VirtualSection};
        let mut catalog = Terrain::default();
        catalog.rules.atlas_size = [16, 16];
        catalog.rules.words.push(vec![0, 2, 0, 0x100010]);
        let face = quad(0.1, 0, 0).tile.unwrap();
        let mesh = |x, layer, fluid: Option<u32>| {
            let mut mesh = Mesh::default();
            let rule = if let Some(flags) = fluid {
                mesh.fluid_uv.push([flags, 0, 0, 0, 0, 0, 0, 0, 0]);
                FLUID
            } else {
                0
            };
            mesh.cells.push(
                face.cell([x, 0., layer], rule, [0; 2], 0xffffff, [0; 3])
                    .unwrap(),
            );
            mesh
        };
        let mut old = VirtualSection::default();
        old.replace(0, mesh(15., 0., None));
        old.replace(1, mesh(16., 0., None));
        old.replace(4, mesh(15., 16., Some(0)));
        let mut packer = RectanglePacker::default();
        let (baseline, mut cache) = old.pack_update(None, &catalog, &mut packer);
        assert_eq!(baseline.0.len(), 2);
        catalog.prepare_workers().unwrap();
        let mut edit = VirtualSection::default();
        edit.replace(4, mesh(15., 16., Some(8)));
        assert!(edit.retain_changes(&old));
        let (candidate, rejected) = edit.pack_update(Some((&old, &cache)), &catalog, &mut packer);
        assert_ne!(candidate.1, baseline.1);
        assert_eq!(candidate, edit.pack_over(Some(&old), &catalog, &mut packer));
        drop(rejected);
        assert_eq!(baseline, old.pack_over(None, &catalog, &mut packer));
        let (retry, mut accepted) = edit.pack_update(Some((&old, &cache)), &catalog, &mut packer);
        assert_eq!(candidate, retry);
        accepted.inherit(&mut cache);
        edit.inherit_unchanged(&mut old);
        let mut remove = VirtualSection::default();
        remove.replace(1, Mesh::default());
        let (last, _) = remove.pack_update(Some((&edit, &accepted)), &catalog, &mut packer);
        assert_eq!(last, remove.pack_over(Some(&edit), &catalog, &mut packer));
        assert_ne!(last.0, retry.0);
        assert_eq!(last.0.len(), 2);
    }

    #[test]
    fn cutout_square_templates_cover_the_same_cells_and_keep_their_world_origin() {
        let face = quad(0.1, 0, 0).tile.unwrap();
        let maps = std::array::from_fn(|level| mc_opacity::Coverage {
            indices: [2 * level as u32, 2 * level as u32 + 1],
            exact: true,
        });
        let mut rules = Rules {
            atlas_size: [16, 16],
            ..Default::default()
        };
        let rule = rules.fixed(face);
        rules.tile_maps.push([Some(maps), None]);
        let mut mesh = Mesh::default();
        let color = 0x01ffffff;
        let mut expected = [[false; 7]; 5];
        for (y, row) in expected.iter_mut().enumerate() {
            for (x, present) in row.iter_mut().enumerate() {
                if x == 5 && y == 2 {
                    continue;
                }
                *present = true;
                mesh.cells.push(
                    face.cell([x as f32, y as f32, 0.], rule, [0; 2], color, [0; 3])
                        .unwrap(),
                );
            }
        }
        let mut out = Mesh::default();
        BandScratch::default().merge(
            std::iter::once((&mesh, mesh.cells.as_slice())),
            &rules,
            [-31, 15, 0],
            &mut out,
        );
        let mut seen = [[false; 7]; 5];
        let mut sizes = 0;
        assert_eq!(out.opacity.len(), out.positions.len());
        for (i, &(index, pair)) in out.opacity.iter().enumerate() {
            let [_, w, h, _, _, sx, sy, _]: [u32; 8] = bytemuck::cast(out.uv[i]);
            let x = out.positions[i][0][0] as usize;
            let y = out.positions[i][0][1] as usize;
            assert_eq!(w, h);
            assert!(w.is_power_of_two() && w <= mc_opacity::MAX_REPEAT);
            assert_eq!(index, i);
            assert_eq!(pair, maps[w.ilog2() as usize].indices);
            assert_eq!(out.colors[i] & (1 << 24), 0);
            assert_eq!([sx as i32, sy as i32], [-31 + x as i32, 15 + y as i32]);
            sizes |= w;
            for row in &mut seen[y..y + h as usize] {
                for cell in &mut row[x..x + w as usize] {
                    assert!(!*cell);
                    *cell = true
                }
            }
        }
        assert_eq!(sizes, 7);
        assert_eq!(seen, expected);
    }

    #[test]
    fn projected_uv_keeps_swapped_axes_and_subpixel_corners() {
        let rules = Rules {
            atlas_size: [64, 32],
            ..Default::default()
        };
        // atlas 纹素 (20,4) → (20,12) → (4,12) → (4,4)，首角位于第二条对角线。
        let mut uv = [0; 9];
        uv[0] = 1;
        for (i, [x, y]) in [[20., 4.], [20., 12.], [4., 12.], [4., 4.]]
            .into_iter()
            .enumerate()
        {
            uv[1 + 2 * i] = (x / 64.0f32).to_bits();
            uv[2 + 2 * i] = (y / 32.0f32).to_bits();
        }
        assert_eq!(rules.leaf(uv), [0, 7, 20 | (4 << 16), 4 | (12 << 16)]);
        uv[3] = (19.5f32 / 64.).to_bits();
        let general = rules.leaf(uv);
        assert_eq!(&general[..6], &[0, 1, 4, 4, 19, 11]);
        assert_eq!(
            general[6..]
                .iter()
                .map(|&v| f32::from_bits(v))
                .collect::<Vec<_>>(),
            [16., 0., 15.5, 8., 0., 8., 0., 0.]
        );
    }

    #[test]
    fn partial_and_sloping_faces_keep_the_original_geometry() {
        let mut points = quad(0., 0, 0).points;
        points[0][0] = 0.25;
        assert!(Face::read(&points).is_none());
        points[0][0] = 0.;
        points[0][2] = 0.001;
        assert!(Face::read(&points).is_none());
    }

    #[test]
    fn matching_raw_sheets_share_coverage_only_when_triangle_interpolation_agrees() {
        let sheet = || {
            let mut q = quad(0.1, 0, 0);
            q.tile = None; // 非方块整面的裸片。
            q
        };
        let front = sheet();
        let mut back = sheet();
        back.points.reverse();
        let shared = Part::new(vec![front, back]);
        assert_eq!(shared.quads.len(), 1);
        assert_eq!(shared.quads[0].flags, 1);

        let mut front = sheet();
        front.points[2][3] = 0.75;
        let mut back = sheet();
        back.points = front.points;
        back.points.reverse();
        let separate = Part::new(vec![front, back]);
        assert_eq!(separate.quads.len(), 2);
        assert!(separate.quads.iter().all(|q| q.flags == 3));
    }

    #[test]
    fn opposite_sheets_keep_each_windings_uv_and_single_sheets_stay_two_sided() {
        let front = quad(0.1, 0, 0);
        let mut back = quad(0.1, 1, 0);
        back.points.reverse();
        let back_uv = back.points.map(|p| [p[3], p[4]]);
        let part = Part::new(vec![front, back, quad(0.5, 0, 0)]);
        assert_eq!(
            part.quads.iter().map(|q| q.flags).collect::<Vec<_>>(),
            [3, 3, 1]
        );
        assert_eq!(part.quads[1].points.map(|p| [p[3], p[4]]), back_uv);
    }
}
