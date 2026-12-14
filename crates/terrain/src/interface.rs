//! PT 的实体接触面。在建网阶段裁出两个方块真正相接的区域。同种方块去掉
//! 共享内壁，异种介质各保留一个单面，命中进入侧即可取得目标 UV 和消光系数。
use super::{Mesh, ModelQuad, Part, state::Block};
type Points = [[f32; 5]; 4];

const CONTACT: u32 = 16 | 2;

// 部分模型（如铁栏杆）已有一对内缩的单面贴片，又在方块边界重复画了
// 朝外的一侧。只消除同部件、同绕序、同材质和逐顶点 UV 完全一致的多余
// 裸片。保留内缩的一对，使另一侧贴图与相邻方块的遮挡关系不变。
pub(super) fn remove_extra_caps(quads: &mut Vec<ModelQuad>) {
    if !quads.iter().any(|q| q.face == 6 && q.flags & 31 == 2) {
        return;
    }
    let mut i = 0;
    while i < quads.len() {
        let q = &quads[i];
        if q.face == 6
            && q.flags & 31 == 0
            && q.emission == 0
            && q.tile.is_none()
            && let Some((_, n)) = q.boundary()
            && quads.iter().any(|b| {
                b.face == 6
                    && b.flags == q.flags | 2
                    && b.emission == 0
                    && b.tint == q.tint
                    && b.sprite == q.sprite
                    && b.points[0][n] > 0.
                    && b.points[0][n] < 1.
                    && (q.points[0][n] - b.points[0][n]).abs() < 0.0001
                    && q.points
                        .iter()
                        .zip(&b.points)
                        .all(|(p, r)| (0..5).all(|k| k == n || p[k] == r[k]))
            })
        {
            quads.remove(i);
        } else {
            i += 1;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Rect {
    lo: [f32; 2],
    hi: [f32; 2],
}
fn axes(n: usize) -> [usize; 2] {
    [(n + 1) % 3, (n + 2) % 3]
}
impl Rect {
    fn from(p: &Points, n: usize) -> Self {
        Self {
            lo: axes(n).map(|a| p[0][a].min(p[2][a])),
            hi: axes(n).map(|a| p[0][a].max(p[2][a])),
        }
    }
    fn intersect(self, b: Self) -> Option<Self> {
        let r = Self {
            lo: [0, 1].map(|a| self.lo[a].max(b.lo[a])),
            hi: [0, 1].map(|a| self.hi[a].min(b.hi[a])),
        };
        (r.lo[0] < r.hi[0] && r.lo[1] < r.hi[1]).then_some(r)
    }
    // 按原绕序逐角裁剪。只允许仿射 UV，切面后保留同一张纹理的原始子区间。
    fn crop(self, p: &Points, n: usize) -> Points {
        let [a, b, _, d] = *p;
        let [u, v] = axes(n);
        let (i, j) = if a[u] != b[u] { (u, v) } else { (v, u) };
        p.map(|mut q| {
            q[u] = q[u].clamp(self.lo[0], self.hi[0]);
            q[v] = q[v].clamp(self.lo[1], self.hi[1]);
            let s = (q[i] - a[i]) / (b[i] - a[i]);
            let t = (q[j] - a[j]) / (d[j] - a[j]);
            for k in 3..5 {
                q[k] = a[k] + s * (b[k] - a[k]) + t * (d[k] - a[k]);
            }
            q
        })
    }
}

impl ModelQuad {
    // 顶底常标为不剔除，着色方向也允许覆写。以真实绕序识别轴向矩形。
    fn plane(&self) -> Option<(usize, usize)> {
        let [a, b, c, d] = self.points;
        let n = (0..3).find(|&i| a[i] == b[i] && a[i] == c[i] && a[i] == d[i])?;
        let [u, v] = axes(n);
        let sign = (b[u] - a[u]) * (d[v] - a[v]) - (b[v] - a[v]) * (d[u] - a[u]);
        if sign == 0.
            || !((a[u] == b[u] && b[v] == c[v] && c[u] == d[u] && d[v] == a[v])
                || (a[v] == b[v] && b[u] == c[u] && c[v] == d[v] && d[u] == a[u]))
        {
            return None;
        }
        let face = [4, 0, 2][n] + usize::from(sign > 0.);
        Some((face, n))
    }
    pub(super) fn boundary(&self) -> Option<(usize, usize)> {
        let (face, n) = self.plane()?;
        (self.points[0][n] == (face & 1) as f32 && (self.face == 6 || self.face == face as u32))
            .then_some((face, n))
    }
    pub(super) fn affine_uv(&self) -> bool {
        let [a, b, c, d] = self.points;
        (3..5).all(|k| f64::from(a[k]) + f64::from(c[k]) == f64::from(b[k]) + f64::from(d[k]))
    }
}

// 仅在资源安装时验证同心双壳。每层都必须是六面闭合长方体，内壳严格在外壳内。
// 资源包若换成别的拓扑或发光贴花，仍使用原模型。
pub(super) fn nested_shell(block: &Block, parts: &[Part]) -> bool {
    let Some([id]) = block.fixed_parts.as_deref() else {
        return false;
    };
    let Some(part) = parts.get(*id as usize) else {
        return false;
    };
    if part.quads.len() != 12 || block.emission != 0 {
        return false;
    }
    let mut mask = 0;
    let mut bounds = [0.; 6];
    for q in &part.quads {
        if q.flags & 17 != 16 || q.emission != 0 || q.tint != u32::MAX || !q.affine_uv() {
            return false;
        }
        if q.face == 6 {
            let Some((face, n)) = q.plane() else {
                return false;
            };
            let x = q.points[0][n];
            if x <= 0. || x >= 1. {
                return false;
            }
            bounds[face] = x;
            mask |= 1 << (6 + face);
        } else if q.tile.is_some_and(|t| t.on_boundary(q.face)) {
            mask |= 1 << q.face;
        }
    }
    if mask != 4095 || (0..3).any(|i| bounds[2 * i] >= bounds[2 * i + 1]) {
        return false;
    }
    let lo = [bounds[4], bounds[0], bounds[2]];
    let hi = [bounds[5], bounds[1], bounds[3]];
    part.quads.iter().filter(|q| q.face == 6).all(|q| {
        let (_, n) = q.plane().unwrap();
        Rect::from(&q.points, n)
            == Rect {
                lo: axes(n).map(|a| lo[a]),
                hi: axes(n).map(|a| hi[a]),
            }
    })
}
pub(super) fn inner_shell(
    q: &ModelQuad,
    quads: &[ModelQuad],
    offset: [f32; 3],
    rgb: u32,
    mesh: &mut Mesh,
) {
    let (face, n) = q.plane().unwrap();
    let outer = quads.iter().find(|p| p.face == face as u32).unwrap();
    // 从内壳返回外壳时重新进入外层材质。背面用外壁投影的 UV，不复用内壳的染色。
    let mut back = Rect::from(&q.points, n).crop(&outer.points, n);
    for p in &mut back {
        p[n] = q.points[0][n];
    }
    back.reverse();
    mesh.quad(&q.points, offset, rgb, q.flags | CONTACT, 0);
    mesh.quad(
        &back,
        offset,
        rgb,
        ((face as u32 ^ 1) + 1) << 5 | CONTACT,
        0,
    );
}

pub(super) enum Surface {
    Exterior,
    Contact,
    Done,
}
#[derive(Default)]
pub(super) struct Cuts {
    remaining: Vec<Rect>,
}
impl Cuts {
    fn start(&mut self, rect: Rect) {
        self.remaining.clear();
        self.remaining.push(rect);
    }
    // 从尚未覆盖的矩形中挖掉交集。每步最多留下四片，多个邻面重叠只扣一次。
    fn remove(&mut self, cut: Rect, mut emit: impl FnMut(Rect)) {
        for index in (0..self.remaining.len()).rev() {
            let mut r = self.remaining[index];
            let Some(hit) = r.intersect(cut) else {
                continue;
            };
            self.remaining.swap_remove(index);
            emit(hit);
            for k in 0..2 {
                if r.lo[k] < hit.lo[k] {
                    let mut strip = r;
                    strip.hi[k] = hit.lo[k];
                    self.remaining.push(strip);
                    r.lo[k] = hit.lo[k];
                }
                if r.hi[k] > hit.hi[k] {
                    let mut strip = r;
                    strip.lo[k] = hit.hi[k];
                    self.remaining.push(strip);
                    r.hi[k] = hit.hi[k];
                }
            }
        }
    }
    pub(super) fn resolve(
        &mut self,
        q: &ModelQuad,
        face: usize,
        n: usize,
        block: &Block,
        other: &Block,
        joined: bool,
        parts: &[Part],
        offset: [f32; 3],
        rgb: u32,
        mesh: &mut Mesh,
    ) -> Surface {
        if other.glass {
            return if joined {
                Surface::Done
            } else {
                Surface::Contact
            };
        }
        let keep_interface = other.glass_pane && !joined;
        if !other.glass_pane {
            if block.emission != 0
                || q.emission != 0
                || other.leaves
                || other.force_cutout
                || other.thin
                || other.fluid.open & (1 << (face ^ 1)) != 0
            {
                return Surface::Exterior;
            }
            if other.fluid.cover[face ^ 1] == 1. {
                return Surface::Done;
            }
        }
        if other.horizontal != 0. || other.vertical != 0. {
            return Surface::Exterior;
        }
        let src = Rect::from(&q.points, n);
        let mut split = false;
        let emission = block.emission.max(q.emission);
        for b in other
            .fixed_parts
            .iter()
            .flatten()
            .filter_map(|&id| parts.get(id as usize))
            .flat_map(|p| &p.quads)
        {
            if b.flags & 17 != if other.glass_pane { 16 } else { 0 }
                || b.boundary() != Some((face ^ 1, n))
            {
                continue;
            }
            let Some(cut) = src.intersect(Rect::from(&b.points, n)) else {
                continue;
            };
            if !split {
                if cut == src {
                    return if keep_interface {
                        Surface::Contact
                    } else {
                        Surface::Done
                    };
                }
                self.start(src);
                split = true;
            }
            self.remove(cut, |r| {
                if keep_interface {
                    mesh.quad(
                        &r.crop(&q.points, n),
                        offset,
                        rgb,
                        (q.flags & !1) | CONTACT,
                        emission,
                    );
                }
            });
        }
        if !split {
            return Surface::Exterior;
        }
        for &r in &self.remaining {
            mesh.quad(&r.crop(&q.points, n), offset, rgb, q.flags, emission);
        }
        Surface::Done
    }
}

// 含水玻璃板只在原版竖向挤出的矩形模型上切水。用上下端盖的投影
// 确认占地，避免把水面切到资源包的装饰片上。
pub(super) fn vertical_pane(b: &Block, parts: &[Part]) -> bool {
    let quads = || {
        b.fixed_parts
            .iter()
            .flatten()
            .filter_map(|&id| parts.get(id as usize))
            .flat_map(|p| &p.quads)
    };
    let mut caps = 0;
    for q in quads() {
        let Some((face, n)) = q.plane() else {
            return false;
        };
        if q.flags & 17 != 16 || !q.affine_uv() {
            return false;
        }
        if n == 1 {
            if q.boundary().is_none()
                || !quads().any(|other| {
                    other.boundary() == Some((face ^ 1, 1))
                        && Rect::from(&q.points, 1) == Rect::from(&other.points, 1)
                })
            {
                return false;
            }
            caps += 1;
        } else if !q.points.iter().all(|p| p[1] == 0. || p[1] == 1.) {
            return false;
        }
    }
    caps > 0
}

pub(super) struct Wet<'a> {
    pub(super) block: &'a Block,
    pub(super) parts: &'a [Part],
    pub(super) bottom: f32,
    pub(super) top: f32,
    pub(super) rgb: u32,
}
impl Wet<'_> {
    // 水面和水底挖去玻璃截面。水的侧面扣除伸到格边的臂。
    pub(super) fn clip(
        &self,
        cuts: &mut Cuts,
        face: usize,
        points: &Points,
        origin: [f32; 3],
        flags: u32,
        out: &mut Mesh,
    ) -> bool {
        if self.top <= self.bottom {
            return false;
        }
        let n = [1, 1, 2, 2, 0, 0][face];
        let mut split = false;
        for q in self
            .block
            .fixed_parts
            .iter()
            .flatten()
            .flat_map(|&id| &self.parts[id as usize].quads)
        {
            if q.boundary() != Some((face, n)) {
                continue;
            }
            if !split {
                cuts.start(Rect::from(points, n));
                split = true;
            }
            cuts.remove(Rect::from(&q.points, n), |_| {});
        }
        if split {
            for &r in &cuts.remaining {
                out.quad(
                    &r.crop(points, n),
                    origin,
                    self.rgb,
                    flags,
                    self.block.emission,
                );
            }
        }
        split
    }
    // 浸水的内侧壁有两个真实目标介质。只有玻璃到玻璃会启用空气薄壁，
    // 从玻璃出射到水需要水的吸收系数及 IOR，水线上方仍向空气出射。
    pub(super) fn side(&self, q: &ModelQuad, origin: [f32; 3], color: u32, out: &mut Mesh) -> bool {
        if self.top <= self.bottom || q.boundary().is_some() {
            return false;
        }
        let Some((face, n)) = q.plane() else {
            return false;
        };
        if n == 1 {
            return false;
        }
        let [u0, v0, u1, v1] = self.block.fluid.sprites[0];
        let emission = q.emission.max(self.block.emission);
        let portion = |lo: f32, hi: f32| {
            q.points.map(|mut p| {
                let y = p[1];
                p[1] = if y == 0. { lo } else { hi };
                let other = q
                    .points
                    .iter()
                    .find(|a| a[1] != y && a[0] == p[0] && a[2] == p[2])
                    .unwrap();
                let t = if y == 0. { lo } else { 1. - hi };
                for i in 3..5 {
                    p[i] += t * (other[i] - p[i]);
                }
                p
            })
        };
        for (lo, hi) in [(0., self.bottom), (self.top, 1.)] {
            if hi > lo {
                out.quad(&portion(lo, hi), origin, color, q.flags, emission);
            }
        }
        let glass = portion(self.bottom, self.top);
        out.quad(&glass, origin, color, q.flags | CONTACT, emission);
        let mut water = glass.map(|[x, y, z, _, _]| {
            [
                x,
                y,
                z,
                u0 + (u1 - u0) * if n == 0 { z } else { x },
                v0 + (v1 - v0) * (1. - y),
            ]
        });
        water.reverse();
        out.quad(
            &water,
            origin,
            self.rgb,
            (((face as u32 ^ 1) + 1) << 5) | CONTACT,
            0,
        );
        true
    }
}
