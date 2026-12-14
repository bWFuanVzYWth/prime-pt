//! Minecraft 26.3 Block.shouldRenderFace：先判满面和方块的 skipRendering，再测试形状之差。
//! 状态和形状仅在资源安装时构造，捕获任务按状态 ID 直接索引只读表。
use super::{Reader, Result, state};

struct Block {
    family: u32,
    fluid: u32,
    needs_tint: bool,
    flags: u32,
    shapes: [usize; 6],
    open_opposite: u32,
    partial_opposite: u32,
}
pub(super) struct Rules {
    blocks: Vec<Block>,
    shapes: Vec<[Footprint; 3]>,
}
const EPS: f64 = 1.0e-7;
struct Strip {
    start: f64,
    end: f64,
    spans: Vec<[f64; 2]>,
}
struct Footprint(Vec<Strip>);
impl Footprint {
    fn new(boxes: &[[f64; 6]], axis: usize) -> Self {
        let (u, v) = [(0, 2), (0, 1), (2, 1)][axis];
        let mut edges: Vec<_> = boxes.iter().flat_map(|b| [b[u], b[u + 3]]).collect();
        edges.sort_by(f64::total_cmp);
        edges.dedup();
        let mut strips = Vec::new();
        for e in edges.windows(2) {
            let mut spans: Vec<_> = boxes
                .iter()
                .filter(|b| b[u] <= e[0] && b[u + 3] >= e[1])
                .map(|b| [b[v], b[v + 3]])
                .collect();
            spans.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]));
            let mut merged: Vec<[f64; 2]> = Vec::new();
            for [a, b] in spans {
                if let Some(last) = merged.last_mut()
                    && a <= last[1] + EPS
                {
                    last[1] = last[1].max(b);
                } else {
                    merged.push([a, b]);
                }
            }
            if !merged.is_empty() {
                strips.push(Strip {
                    start: e[0],
                    end: e[1],
                    spans: merged,
                });
            }
        }
        Self(strips)
    }
    // A 的每个条带都被 B 完整覆盖时，ONLY_FIRST 为空。
    fn covered(&self, other: &Self) -> bool {
        self.0.iter().all(|a| {
            let mut x = a.start;
            for b in &other.0 {
                if b.end <= x + EPS {
                    continue;
                }
                if b.start > x + EPS
                    || !a.spans.iter().all(|p| {
                        b.spans
                            .iter()
                            .any(|q| q[0] <= p[0] + EPS && q[1] >= p[1] - EPS)
                    })
                {
                    return false;
                }
                x = b.end;
                if x >= a.end - EPS {
                    return true;
                }
            }
            false
        })
    }
}
impl Rules {
    pub(super) fn read(r: &mut Reader, states: &state::States) -> Result<Self> {
        let count = r.word()? as usize;
        let mut blocks = Vec::new();
        for id in 0..count {
            if r.word()? as usize != id {
                return Err("noncontiguous block state registry");
            }
            let family = r.word()?;
            let flags = r.word()?;
            let mut shapes = [0; 6];
            for s in &mut shapes {
                *s = r.word()? as usize;
            }
            let state = states
                .get(id as u32)
                .ok_or("missing raw state definition")?;
            let fluid = state.fluid.kind;
            let needs_tint = fluid == 1 || !matches!(state.tint, super::tint::Tint::Constant(_));
            let opposite_mask = |matches: fn(usize) -> bool| {
                (0..6).fold(0, |m, d| m | (u32::from(matches(shapes[d ^ 1])) << d))
            };
            blocks.push(Block {
                family,
                fluid,
                needs_tint,
                flags,
                open_opposite: opposite_mask(|s| s == 0),
                partial_opposite: opposite_mask(|s| s > 1),
                shapes,
            });
        }
        let mut shapes = Vec::new();
        for _ in 0..r.word()? {
            let mut boxes = Vec::new();
            for _ in 0..r.word()? {
                let mut b = [0.; 6];
                for x in &mut b {
                    *x = r.double()?;
                }
                boxes.push(b);
            }
            shapes.push(std::array::from_fn(|axis| Footprint::new(&boxes, axis)));
        }
        if blocks
            .iter()
            .flat_map(|b| b.shapes)
            .any(|id| id >= shapes.len())
        {
            return Err("unknown face shape");
        }
        Ok(Self { blocks, shapes })
    }
    pub(super) fn needs_tint(&self, id: u32) -> bool {
        self.blocks.get(id as usize).is_some_and(|b| b.needs_tint)
    }
    // family 来自 BuiltInRegistries.BLOCK，不受含水、朝向及连接属性影响。
    pub(super) fn same_block(&self, a: u32, b: u32) -> bool {
        matches!((self.blocks.get(a as usize), self.blocks.get(b as usize)),
            (Some(a), Some(b)) if a.family == b.family)
    }
    pub(super) fn mask(&self, id: u32, other: u32, cutout: bool) -> Result<u32> {
        let a = self.blocks.get(id as usize).ok_or("unknown face state")?;
        let b = self
            .blocks
            .get(other as usize)
            .ok_or("unknown neighbor state")?;
        let kind = a.flags & 7;
        let same = a.family == b.family;
        let skip = match kind {
            1 if same => 63,
            2 => {
                let mut skip = 0;
                for d in 0..6 {
                    let opposite = 1 << (d ^ 1);
                    let connects =
                        same || (a.flags & b.flags & 8 != 0 && (b.flags >> 5) & opposite != 0);
                    if connects
                        && (d < 2
                            || (a.flags >> 11) & (1 << d) != 0 && (b.flags >> 11) & opposite != 0)
                    {
                        skip |= 1 << d;
                    }
                }
                skip
            }
            3 if !cutout && b.flags & 7 == 3 => 63,
            4 if b.flags & 16 != 0 => 3,
            5 if a.fluid != 0 && a.fluid == b.fluid => 63,
            _ => 0,
        };
        let mut mask = b.open_opposite & !skip;
        let mut partial = b.partial_opposite & !skip;
        while partial != 0 {
            let d = partial.trailing_zeros() as usize;
            partial &= partial - 1;
            let left = a.shapes[d];
            let right = b.shapes[d ^ 1];
            if left == 0
                || (left != right && !self.shapes[left][d / 2].covered(&self.shapes[right][d / 2]))
            {
                mask |= 1 << d;
            }
        }
        Ok(mask)
    }
}
