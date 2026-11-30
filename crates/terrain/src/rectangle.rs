use super::{Mesh, ModelQuad, Part, model::Model};
use laser_engine::rectangle_decomposition::optimal::{QuadLeaf64, SparseOptimalScratch64};
use std::{collections::BTreeMap, num::NonZeroU16};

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
    keys: BTreeMap<Vec<u32>, u32>,
    words: Vec<Vec<u32>>,
}
impl Rules {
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
        match model {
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
            Model::Multipart(children) => {
                let mut iter = children.iter().filter(|m| contains(m, source));
                let child = iter.next().or_else(|| {
                    children
                        .iter()
                        .find(|m| self.recipe(m, parts, q, rank, source).is_some())
                })?;
                let mut words = self.recipe(child, parts, q, rank, source)?;
                if words[0] != 0 {
                    words.insert(0, 2);
                }
                Some(words)
            }
            Model::Weighted { total, entries } => {
                let branches: Vec<_> = entries
                    .iter()
                    .map(|(_, m)| self.recipe(m, parts, q, rank, source))
                    .collect();
                let first = branches.iter().flatten().next()?;
                if first[0] == 0 && branches.iter().flatten().all(|b| b == first) {
                    return Some(first.clone());
                }
                let mut words = vec![1, *total];
                words.resize(2 + 2 * entries.len(), 0);
                for (i, ((end, _), branch)) in entries.iter().zip(&branches).enumerate() {
                    words[2 + 2 * i] = *end;
                    words[3 + 2 * i] = words.len() as u32;
                    words.extend(branch.as_ref().unwrap_or(first));
                }
                Some(words)
            }
        }
    }
}

fn compatible(a: &ModelQuad, b: &ModelQuad) -> bool {
    a.sprite == b.sprite
        && a.tint == b.tint
        && a.flags == b.flags
        && a.tile
            .zip(b.tile)
            .is_some_and(|(a, b)| a.dir == b.dir && a.depth == b.depth)
}
fn contains(model: &Model, id: u32) -> bool {
    match model {
        Model::Part(i) => *i == id,
        Model::Weighted { entries, .. } => entries.iter().any(|(_, m)| contains(m, id)),
        Model::Multipart(children) => children.iter().any(|m| contains(m, id)),
        Model::Empty => false,
    }
}
// 最高位标识 section 局部的流体 UV，发布时按批次统一编号。
pub(super) const FLUID: u32 = 1 << 31;
pub(super) const OVERLAY: u32 = 1 << 27;
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Cell {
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
                cells[j].detail = Some((top.rule, top.sprite, top.rgb_flags & 0xffffff));
                cells.swap_remove(i);
                continue;
            }
        }
        i += 1;
    }
}
/// 一个发布者复用一份分解暂存。每个格子只属于所属批次，更新沿用未变 section 的候选面。
pub struct RectanglePacker {
    scratch: Box<SparseOptimalScratch64>,
    cells: Vec<Cell>,
    leaves: Vec<QuadLeaf64>,
}
impl Default for RectanglePacker {
    fn default() -> Self {
        Self {
            scratch: Box::new(SparseOptimalScratch64::new()),
            cells: Vec::new(),
            leaves: Vec::new(),
        }
    }
}
impl RectanglePacker {
    pub(super) fn merge<'a>(
        &mut self,
        meshes: impl Iterator<Item = &'a Mesh> + Clone,
        rules: &Rules,
        world: [i32; 3],
        out: &mut Mesh,
    ) -> Vec<u32> {
        self.cells.clear();
        let mut fluid: Vec<_> = meshes
            .clone()
            .flat_map(|m| m.fluid_uv.iter().copied())
            .collect();
        fluid.sort_unstable();
        fluid.dedup();
        for mesh in meshes {
            self.cells.extend(mesh.cells.iter().copied().map(|mut c| {
                if c.rule & FLUID != 0 {
                    let uv = &mesh.fluid_uv[(c.rule & !FLUID) as usize];
                    c.rule = FLUID | fluid.binary_search(uv).unwrap() as u32;
                }
                c
            }));
        }
        self.cells.sort_unstable();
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
        extra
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
        u as u32,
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

    fn quad(depth: f32, rotation: usize, sprite: u32) -> ModelQuad {
        let corners = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]];
        let points = std::array::from_fn(|i| {
            let [x, y] = corners[i];
            let [u, v] = corners[(i + rotation) % 4];
            [x, y, depth, u, v]
        });
        ModelQuad {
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
        let words = RectanglePacker::default().merge(meshes.iter(), &rules, [-64, 0, 0], &mut out);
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
