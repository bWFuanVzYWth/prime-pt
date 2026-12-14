//! 遍历 scene.bin 引用的全部建网结果。离线审计不修改存档和导出缓存。
//! 输出每类候选及纹理组合的数量和首个定位点。共面、开放边与不同 UV 都可能是合法建模。
use rayon::prelude::*;
use std::{collections::BTreeMap, io, path::Path};
use terrain::{ExportResources, RectanglePacker, Terrain, VirtualSection, section_path};
type V = [f32; 3];
type Coord = [i32; 3];
type Quad = [V; 4];
const TILED: u32 = 1 << 26;
const MEDIUM: u32 = 1 << 28;
const NEAR: f64 = 1. / 512.;

struct Atlas {
    size: [usize; 2],
    ids: Vec<u16>,
    names: Vec<String>,
    water: Vec<bool>,
}
impl Atlas {
    fn read(mut bytes: &[u8]) -> io::Result<Self> {
        fn word(b: &mut &[u8]) -> io::Result<usize> {
            Ok(u32::from_le_bytes(
                b.split_off(..4)
                    .ok_or_else(|| io::Error::other("short atlas"))?
                    .try_into()
                    .unwrap(),
            ) as usize)
        }
        let size = [word(&mut bytes)?, word(&mut bytes)?];
        if size.contains(&0) || size[0] * size[1] > 1 << 28 {
            return Err(io::Error::other("invalid atlas size"));
        }
        let mut ids = vec![0; size[0] * size[1]];
        let mut names = vec!["unknown".into()];
        let mut water = vec![false];
        for _ in 0..word(&mut bytes)? {
            let [x, y, w, h, n] = [
                word(&mut bytes)?,
                word(&mut bytes)?,
                word(&mut bytes)?,
                word(&mut bytes)?,
                word(&mut bytes)?,
            ];
            let name = std::str::from_utf8(
                bytes
                    .split_off(..n)
                    .ok_or_else(|| io::Error::other("short sprite"))?,
            )
            .map_err(io::Error::other)?;
            if x + w > size[0] || y + h > size[1] {
                return Err(io::Error::other("invalid sprite bounds"));
            }
            for j in y..y + h {
                ids[j * size[0] + x..j * size[0] + x + w]
                    .fill(u16::try_from(names.len()).map_err(io::Error::other)?);
            }
            let name = name
                .trim_start_matches("minecraft:block/")
                .trim_end_matches("#optical");
            names.push(name.to_owned());
            water.push(matches!(
                name,
                "water_flow" | "water_still" | "water_overlay"
            ));
        }
        Ok(Self {
            size,
            ids,
            names,
            water,
        })
    }
    // UV 叶与渲染器的 tile_pixel 一致，仅用于给诊断样本标注 sprite。
    fn sprite(&self, flags: u32, uv: &[u32], rules: &[u32]) -> u16 {
        let [x, y] = if flags & TILED != 0 {
            let mut r = &rules[uv[0] as usize..];
            if flags & (1 << 27) != 0 {
                r = &r[r[0] as usize..];
            }
            while r[0] != 0 {
                let skip = match r[0] {
                    2 => 1,
                    1 if r[3] > 0 => r[3] as usize,
                    _ => return 0,
                };
                r = &r[skip..];
            }
            if r[1] & 2 != 0 {
                [
                    ((r[2] & 65535) + (r[3] & 65535)) >> 1,
                    ((r[2] >> 16) + (r[3] >> 16)) >> 1,
                ]
            } else {
                [r[2], r[3]]
            }
        } else {
            [0, 1].map(|a| {
                ((0..4).map(|k| f32::from_bits(uv[2 * k + a])).sum::<f32>()
                    * 0.25
                    * self.size[a] as f32) as u32
            })
        };
        if x as usize >= self.size[0] || y as usize >= self.size[1] {
            return 0;
        }
        self.ids[y as usize * self.size[0] + x as usize]
    }
}

#[derive(Default)]
struct Stats {
    checked: u64,
    quads: u64,
    invalid: u64,
    degenerate: u64,
    folded: u64,
    glass: u64,
    water: u64,
    issues: BTreeMap<(&'static str, u16, u16), (u64, [f64; 3])>,
}
impl Stats {
    fn add(&mut self, kind: &'static str, a: u16, b: u16, pos: [f64; 3]) {
        self.issues
            .entry((kind, a.min(b), a.max(b)))
            .or_insert((0, pos))
            .0 += 1;
    }
    fn merge(&mut self, other: Self) {
        self.checked += other.checked;
        self.quads += other.quads;
        self.invalid += other.invalid;
        self.degenerate += other.degenerate;
        self.folded += other.folded;
        self.glass += other.glass;
        self.water += other.water;
        for (key, (n, pos)) in other.issues {
            self.issues.entry(key).or_insert((0, pos)).0 += n;
        }
    }
}
fn sub(a: V, b: V) -> V {
    [0, 1, 2].map(|i| a[i] - b[i])
}
fn dot(a: V, b: V) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V, b: V) -> V {
    [0, 1, 2].map(|i| a[(i + 1) % 3] * b[(i + 2) % 3] - a[(i + 2) % 3] * b[(i + 1) % 3])
}
fn world(c: Coord, p: V) -> [f64; 3] {
    [0, 1, 2].map(|i| f64::from(c[i]) * 64. + f64::from(p[i]))
}

#[derive(Clone, Copy)]
struct Face {
    d: f64,
    lo: [f32; 2],
    hi: [f32; 2],
    id: u16,
    flags: u8,
    positive: bool,
    // 轴对齐矩形用投影区间；其余三角形需要分离轴测试。
    poly: Option<[[f32; 2]; 3]>,
}
impl Face {
    fn single(self) -> bool {
        self.flags & 2 != 0
    }
    fn medium(self) -> bool {
        self.flags & 16 != 0
    }
}
fn overlaps(a: &Face, b: &Face) -> bool {
    if (0..2).any(|i| a.lo[i] >= b.hi[i] || b.lo[i] >= a.hi[i]) {
        return false;
    }
    for tri in [a.poly, b.poly].into_iter().flatten() {
        for i in 0..3 {
            let p = tri[i];
            let q = tri[(i + 1) % 3];
            let axis = [q[1] - p[1], p[0] - q[0]];
            let interval = |f: &Face| {
                let project = |v: [f32; 2]| {
                    f64::from(axis[0]) * f64::from(v[0]) + f64::from(axis[1]) * f64::from(v[1])
                };
                if let Some(t) = f.poly {
                    let v = t.map(project);
                    (v[0].min(v[1]).min(v[2]), v[0].max(v[1]).max(v[2]))
                } else {
                    let v = [0, 1].map(|k| if axis[k] < 0. { f.hi[k] } else { f.lo[k] });
                    let w = [0, 1].map(|k| if axis[k] < 0. { f.lo[k] } else { f.hi[k] });
                    (project(v), project(w))
                }
            };
            let (al, ah) = interval(a);
            let (bl, bh) = interval(b);
            if al >= bh || bl >= ah {
                return false;
            }
        }
    }
    true
}
fn classify(a: &Face, b: &Face) -> &'static str {
    if (a.d - b.d).abs() > 1e-11 {
        if a.positive != b.positive && a.single() && b.single() {
            return "near_sided";
        }
        return if (a.d - b.d).abs() < 0.0001 {
            "near_tight"
        } else {
            "near"
        };
    }
    if a.positive == b.positive {
        return "same_winding";
    }
    if a.single() && b.single() {
        if a.medium() && b.medium() {
            "contact"
        } else if a.id != b.id {
            "sided_distinct"
        } else {
            "sided"
        }
    } else if a.medium() || b.medium() {
        "ambiguous_medium"
    } else {
        "ambiguous_sheet"
    }
}
fn scan(stats: &mut Stats, c: Coord, axis: usize, normal: V, faces: &mut [Face], seam: bool) {
    faces.sort_unstable_by(|a, b| {
        a.d.total_cmp(&b.d)
            .then_with(|| a.lo[0].total_cmp(&b.lo[0]))
    });
    let mut start = 0;
    while start < faces.len() {
        let d = faces[start].d;
        let end = start + faces[start..].partition_point(|f| f.d == d);
        let mut next = start;
        while next < faces.len() && faces[next].d - d <= NEAR {
            let plane = faces[next].d;
            let stop = next + faces[next..].partition_point(|f| f.d == plane);
            let mut first = next;
            for i in start..end {
                let a = &faces[i];
                while first < stop && faces[first].hi[0] <= a.lo[0] {
                    first += 1;
                }
                let begin = if next == start { i + 1 } else { first };
                for b in &faces[begin..stop] {
                    if b.lo[0] >= a.hi[0] {
                        break;
                    }
                    if seam && (a.flags ^ b.flags) & 128 == 0 {
                        continue;
                    }
                    if !overlaps(a, b) {
                        continue;
                    }
                    let mut p = [0.; 3];
                    for k in 0..2 {
                        p[(axis + 1 + k) % 3] = a.lo[k].max(b.lo[k]);
                    }
                    p[axis] = (d as f32 - dot(normal, p)) / normal[axis];
                    stats.add(classify(a, b), a.id, b.id, world(c, p));
                }
            }
            next = stop;
        }
        start = end;
    }
}

// 以有向边的起止事件做抵消。整条长边与多段反向短边等价，矩形合并的 T 点不报裂缝。
// 表面在实心遮挡物处也可能终止；统计的是未配平端点，不能直接当作漏光数量。
#[derive(Clone, Copy)]
struct Event {
    p: [u64; 3],
    direction: [u32; 3],
    water: bool,
    sign: i8,
    id: u16,
}
impl Event {
    fn key(&self) -> (bool, [u64; 3], [u32; 3]) {
        (self.water, self.p, self.direction)
    }
}
fn balance(events: &mut [Event], stats: &mut Stats, mut seam: Option<&mut Vec<Event>>) {
    events.sort_unstable_by_key(Event::key);
    for group in events.chunk_by(|a, b| a.key() == b.key()) {
        let e = group[0];
        if group.iter().map(|e| i32::from(e.sign)).sum::<i32>() == 0 {
            continue;
        }
        let p = e.p.map(f64::from_bits);
        if let Some(out) = seam.as_deref_mut()
            && p.iter().any(|x| x % 64. == 0.)
        {
            out.extend_from_slice(group);
        } else {
            stats.add(
                if e.water { "water_end" } else { "glass_end" },
                e.id,
                e.id,
                p,
            );
        }
    }
}
fn edges(events: &mut Vec<Event>, c: Coord, q: &Quad, id: u16, water: bool) {
    for j in 0..4 {
        let a = q[j];
        let b = q[(j + 1) % 4];
        let delta = sub(b, a);
        let Some(v) = delta.into_iter().find(|&x| x != 0.) else {
            continue;
        };
        let direction = delta.map(|d| if d == 0. { 0 } else { (d / v).to_bits() });
        for (p, sign) in [(a, 1), (b, -1)] {
            events.push(Event {
                p: world(c, p).map(f64::to_bits),
                direction,
                water,
                sign,
                id,
            });
        }
    }
}

#[derive(Default)]
struct Batch {
    stats: Stats,
    pending: Vec<Event>,
    borders: Vec<(Coord, usize, Face)>,
}
// 用实际顶点对应关系比较两侧 UV。不同贴图或镜像 UV 都必须保留两套单面数据。
fn check_sheets(c: Coord, quads: &[Quad], words: &[u32], uv: &[u32], atlas: &Atlas, s: &mut Stats) {
    let mut raw = Vec::new();
    for (i, q) in quads.iter().enumerate() {
        if words[1 + i] & (TILED | MEDIUM) != 0 {
            continue;
        }
        let mut key = q.map(|v| v.map(|x| if x == 0. { 0 } else { x.to_bits() }));
        key.sort_unstable();
        raw.push((key, i));
    }
    raw.sort_unstable();
    for group in raw.chunk_by(|a, b| a.0 == b.0) {
        let [(_, i), (_, j)] = group else { continue };
        let [i, j] = [*i, *j];
        let Some(k) = (0..4).find(|&k| (0..4).all(|n| quads[i][n] == quads[j][(k + 4 - n) % 4]))
        else {
            continue;
        };
        let u = &uv[8 * i..8 * i + 8];
        let v = &uv[8 * j..8 * j + 8];
        if (0..4).all(|n| {
            let m = (k + 4 - n) % 4;
            u[2 * n..2 * n + 2] == v[2 * m..2 * m + 2]
        }) {
            continue;
        }
        let kind = if words[i + 1] & words[j + 1] & (1 << 25) != 0 {
            "uv_sided"
        } else {
            "uv_conflict"
        };
        s.add(
            kind,
            atlas.sprite(words[i + 1], u, &[]),
            atlas.sprite(words[j + 1], v, &[]),
            world(c, quads[i][0]),
        );
    }
}
fn axis_normal(axis: usize) -> V {
    let mut normal = [0.; 3];
    normal[axis] = 1.;
    normal
}

// 每个 64³ 内沿正轴投射两组直线，一组穿过板芯，另一组靠近方块棱。
// 不假设射线起点在空气中；只检查中间无遮挡的相邻两次命中。
// 遮罩面也按实体截断，宁可少报。共面歧义单独统计，不能拿来推断先后顺序。
const OFFSETS: [[f32; 2]; 2] = [[0.471, 0.519], [0.00037, 0.99941]];
#[derive(Clone, Copy)]
struct Hit {
    lane: usize,
    depth: f32,
    id: u16,
    flags: u32,
    exit: bool,
}
impl Hit {
    fn position(self, c: Coord) -> [f64; 3] {
        let mut p = [0.; 3];
        let axis = self.lane / 8192;
        let [du, dv] = OFFSETS[(self.lane / 4096) % 2];
        p[axis] = self.depth;
        p[(axis + 1) % 3] = (self.lane % 64) as f32 + du;
        p[(axis + 2) % 3] = (self.lane / 64 % 64) as f32 + dv;
        world(c, p)
    }
}
fn crossings(c: Coord, quads: &[Quad], words: &[u32], ids: &[u16], atlas: &Atlas, s: &mut Stats) {
    if s.water + s.glass == 0 {
        return;
    }
    let mut hits = Vec::new();
    let mut active = vec![false; 3 * 2 * 4096];
    for medium in [true, false] {
        for (i, &[a, b, d, e]) in quads.iter().enumerate() {
            let flags = words[1 + i];
            if (flags & MEDIUM != 0) != medium {
                continue;
            }
            for (b, d) in [(b, d), (d, e)] {
                let ab = sub(b, a);
                let ad = sub(d, a);
                let n = cross(ab, ad);
                for k in 0..3 {
                    if n[k] == 0. {
                        continue;
                    }
                    let u = (k + 1) % 3;
                    let v = (k + 2) % 3;
                    for (j, [du, dv]) in OFFSETS.into_iter().enumerate() {
                        let span = |x: usize, offset: f32| {
                            let lo = a[x].min(b[x]).min(d[x]) - offset;
                            let hi = a[x].max(b[x]).max(d[x]) - offset;
                            (lo.ceil() as usize)..(hi.ceil() as usize).min(64)
                        };
                        for y in span(v, dv) {
                            for x in span(u, du) {
                                let lane = (2 * k + j) * 4096 + y * 64 + x;
                                if !medium && !active[lane] {
                                    continue;
                                }
                                let p = x as f32 + du - a[u];
                                let q = y as f32 + dv - a[v];
                                let t = (p * ad[v] - q * ad[u]) / n[k];
                                let r = (ab[u] * q - ab[v] * p) / n[k];
                                if t < 0. || r < 0. || t + r > 1. {
                                    continue;
                                }
                                active[lane] = true;
                                hits.push(Hit {
                                    lane,
                                    depth: a[k] + ab[k] * t + ad[k] * r,
                                    id: ids[i],
                                    flags,
                                    exit: n[k] > 0.,
                                });
                            }
                        }
                    }
                }
            }
        }
    }
    hits.sort_unstable_by(|a, b| {
        a.lane
            .cmp(&b.lane)
            .then_with(|| a.depth.total_cmp(&b.depth))
    });
    for line in hits.chunk_by(|a, b| a.lane == b.lane) {
        let mut previous: Option<(bool, u16)> = None;
        for group in line.chunk_by(|a, b| (a.depth - b.depth).abs() < 1e-5) {
            let a = group[0];
            let (inside_before, inside_after) = match group {
                [a] if a.flags & MEDIUM != 0 && a.flags & (1 << 25) == 0 => (a.exit, !a.exit),
                [a, b]
                    if a.exit != b.exit
                        && a.flags & b.flags & (MEDIUM | (1 << 25)) == (MEDIUM | (1 << 25)) =>
                {
                    (true, true)
                }
                _ => {
                    // 穿过单面介质必须同时命中另一侧。跨区的另一半由相邻批次持有。
                    if group.len() == 1 && a.flags & MEDIUM != 0 && a.depth > 0. && a.depth < 64. {
                        s.add("missing_contact", a.id, a.id, a.position(c));
                    }
                    previous = None;
                    continue;
                }
            };
            if let Some((inside, id)) = previous {
                s.checked += 1;
                if inside != inside_before {
                    let kind = match (atlas.water[id as usize], atlas.water[a.id as usize]) {
                        (true, true) => "water_sequence",
                        (false, false) => "glass_sequence",
                        _ => "mixed_sequence",
                    };
                    s.add(kind, id, a.id, a.position(c));
                }
            }
            previous = Some((inside_after, a.id));
        }
    }
}
fn audit(c: Coord, quads: &[Quad], words: &[u32], atlas: &Atlas) -> Batch {
    let n = quads.len();
    let mut batch = Batch::default();
    let s = &mut batch.stats;
    s.quads = n as u64;
    let mut events = Vec::new();
    let mut planes: [Vec<Face>; 3] = Default::default();
    let mut sloped = BTreeMap::<(usize, [u32; 3]), Vec<Face>>::new();
    let (uv, rules) = words[1 + n..].split_at(8 * n);
    let mut ids = vec![0; n];
    check_sheets(c, quads, words, uv, atlas, s);
    for (i, q) in quads.iter().enumerate() {
        let flags = words[1 + i];
        let raw = &uv[8 * i..8 * i + 8];
        if !q.iter().flatten().all(|x| x.is_finite())
            || flags & TILED == 0 && raw.iter().any(|&w| !f32::from_bits(w).is_finite())
        {
            s.invalid += 1;
            continue;
        }
        let id = atlas.sprite(flags, raw, rules);
        ids[i] = id;
        if flags & (MEDIUM | (1 << 24)) == MEDIUM | (1 << 24) {
            s.add("coverage_conflict", id, id, world(c, q[0]));
        }
        if flags & MEDIUM != 0 {
            let water = atlas.water[id as usize];
            if water {
                s.water += 1
            } else {
                s.glass += 1
            }
            edges(&mut events, c, q, id, water);
        }
        let [a, b, d, e] = *q;
        let n0 = cross(sub(b, a), sub(d, a));
        let n1 = cross(sub(d, a), sub(e, a));
        if dot(n0, n0) == 0. || dot(n1, n1) == 0. {
            s.degenerate += 1;
            s.add("degenerate", id, id, world(c, a));
            continue;
        }
        if dot(n0, n1) <= 0. {
            s.folded += 1;
            s.add("folded", id, id, world(c, a));
        }
        let flags = (flags >> 24) as u8 & 31;
        // 常见的矩形直接用区间，避免把一对重合 quad 计成多对三角形。
        if let Some(k) = (0..3).find(|&k| a[k] == b[k] && a[k] == d[k] && a[k] == e[k]) {
            let u = (k + 1) % 3;
            let v = (k + 2) % 3;
            if (a[u] == b[u] && b[v] == d[v] && d[u] == e[u] && e[v] == a[v])
                || (a[v] == b[v] && b[u] == d[u] && d[v] == e[v] && e[u] == a[u])
            {
                let face = Face {
                    d: f64::from(a[k]),
                    lo: [a[u].min(d[u]), a[v].min(d[v])],
                    hi: [a[u].max(d[u]), a[v].max(d[v])],
                    id,
                    flags,
                    positive: n0[k] > 0.,
                    poly: None,
                };
                planes[k].push(face);
                if face.d.abs() <= NEAR || (face.d - 64.).abs() <= NEAR {
                    let mut key = c;
                    let mut f = face;
                    if a[k] > 32. {
                        key[k] += 1;
                        f.d -= 64.;
                        f.flags |= 128;
                    }
                    batch.borders.push((key, k, f));
                }
                continue;
            }
        }
        for (tri, normal) in [([a, b, d], n0), ([a, d, e], n1)] {
            let k = (0..3)
                .max_by(|&i, &j| normal[i].abs().total_cmp(&normal[j].abs()))
                .unwrap();
            let plane = normal.map(|x| if x == 0. { 0. } else { x / normal[k] });
            let projected = tri.map(|p| [p[(k + 1) % 3], p[(k + 2) % 3]]);
            let lo = [0, 1].map(|i| projected.iter().map(|v| v[i]).fold(f32::INFINITY, f32::min));
            let hi = [0, 1].map(|i| {
                projected
                    .iter()
                    .map(|v| v[i])
                    .fold(f32::NEG_INFINITY, f32::max)
            });
            // 平面常数先用非单位法线在 f64 下相加。直接用归一化后的 f32
            // 做点积会把同一张 45° 草片的两侧误报为两个相距数 ULP 的面。
            let distance = (0..3)
                .map(|i| f64::from(a[i]) * f64::from(plane[i]))
                .sum::<f64>()
                / plane
                    .iter()
                    .map(|&x| f64::from(x).powi(2))
                    .sum::<f64>()
                    .sqrt();
            let unit = plane.map(|v| v / dot(plane, plane).sqrt());
            let face = Face {
                d: distance,
                lo,
                hi,
                id,
                flags,
                positive: normal[k] > 0.,
                poly: Some(projected),
            };
            if plane.iter().filter(|&&x| x != 0.).count() == 1 {
                planes[k].push(face)
            } else {
                sloped
                    .entry((k, unit.map(f32::to_bits)))
                    .or_default()
                    .push(face);
            }
        }
    }
    for (k, faces) in planes.iter_mut().enumerate() {
        scan(s, c, k, axis_normal(k), faces, false);
    }
    for ((k, normal), mut faces) in sloped {
        scan(s, c, k, normal.map(f32::from_bits), &mut faces, false);
    }
    balance(&mut events, s, Some(&mut batch.pending));
    if s.invalid == 0 {
        crossings(c, quads, words, &ids, atlas, s);
    }
    batch
}
fn main() -> io::Result<()> {
    let paths = std::env::args_os().skip(1);
    if paths.len() == 0 {
        return Err(io::Error::other("usage: mesh_audit <export-dir> ..."));
    }
    for path in paths {
        let root = Path::new(&path);
        let catalog = std::fs::read(root.join("catalog.bin"))?;
        let scene = ExportResources::load(root, &catalog)?;
        let atlas = Atlas::read(&scene.presets)?;
        let mut terrain = Terrain::default();
        terrain.enable_pbr();
        terrain
            .apply(&catalog, &mut VirtualSection::default(), 0)
            .map_err(io::Error::other)?;
        let mut stats = Stats::default();
        let mut seams = Vec::new();
        let mut borders = BTreeMap::<_, Vec<Face>>::new();
        let mut coords: Vec<_> = scene.sections.iter().map(|&(c, _)| c).collect();
        coords.sort_unstable();
        if coords.windows(2).any(|w| w[0] == w[1]) {
            return Err(io::Error::other("duplicate region"));
        }
        let start = std::time::Instant::now();
        for (i, chunk) in scene.sections.chunks(512).enumerate() {
            let results = chunk
                .par_iter()
                .map_init(RectanglePacker::default, |packer, &(c, key)| {
                    let group = VirtualSection::load(&section_path(root, c), &key)?;
                    let (q, words, _, _) = group.pack_over(None, &terrain, packer);
                    Ok(audit(c, &q, &words, &atlas))
                })
                .collect::<io::Result<Vec<_>>>()?;
            for b in results {
                stats.merge(b.stats);
                seams.extend(b.pending);
                for (key, k, f) in b.borders {
                    let mut neighbor = key;
                    if f.flags & 128 == 0 {
                        neighbor[k] -= 1;
                    }
                    if coords.binary_search(&neighbor).is_ok() {
                        borders.entry((key, k)).or_default().push(f);
                    }
                }
            }
            if i % 10 == 0 {
                eprintln!(
                    "{} / {} groups, {} quads, {:.1}s",
                    (512 * i + chunk.len()),
                    coords.len(),
                    stats.quads,
                    start.elapsed().as_secs_f32()
                );
            }
        }
        for ((c, k), mut faces) in borders {
            scan(&mut stats, c, k, axis_normal(k), &mut faces, true);
        }
        balance(&mut seams, &mut stats, None);
        println!(
            "{} groups={} quads={} invalid={} degenerate={} folded={} glass={} water={} checked={}",
            root.display(),
            coords.len(),
            stats.quads,
            stats.invalid,
            stats.degenerate,
            stats.folded,
            stats.glass,
            stats.water,
            stats.checked
        );
        let mut totals = BTreeMap::new();
        let mut rows: Vec<_> = stats.issues.into_iter().collect();
        rows.sort_by_key(|r| std::cmp::Reverse(r.1.0));
        for ((kind, a, b), (n, p)) in rows {
            *totals.entry(kind).or_insert(0u64) += n;
            println!(
                "{kind}\t{n}\t{}\t{}\t{p:?}",
                atlas.names[a as usize], atlas.names[b as usize]
            );
        }
        println!("totals {totals:?}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, end: f32, z: f32) -> Quad {
        [[x, 0., z], [end, 0., z], [end, 1., z], [x, 1., z]]
    }

    fn atlas() -> Atlas {
        Atlas {
            size: [1; 2],
            ids: vec![0],
            names: vec!["glass".into()],
            water: vec![false],
        }
    }

    #[test]
    fn contact_and_near_planes_across_regions() {
        let f = Face {
            d: 0.,
            lo: [0.; 2],
            hi: [1.; 2],
            id: 0,
            flags: 18,
            positive: true,
            poly: None,
        };
        let back = Face {
            flags: 128 | 18,
            positive: false,
            ..f
        };
        let mut s = Stats::default();
        let mut faces = [
            f,
            back,
            Face {
                lo: [1., 0.],
                hi: [2., 1.],
                ..back
            },
            Face {
                d: -NEAR,
                flags: 128,
                ..back
            },
            Face {
                d: -NEAR * 1.01,
                ..back
            },
        ];
        scan(&mut s, [0; 3], 2, axis_normal(2), &mut faces, true);
        assert_eq!(s.issues.len(), 2);
        assert_eq!(s.issues[&("contact", 0, 0)].0, 1);
        assert_eq!(s.issues[&("near", 0, 0)].0, 1);
    }

    #[test]
    fn split_edge_balances_across_regions() {
        let mut events = Vec::new();
        let mut pending = Vec::new();
        let mut s = Stats::default();
        edges(&mut events, [0; 3], &rect(0., 2., 64.), 0, false);
        balance(&mut events, &mut s, Some(&mut pending));
        assert!(!pending.is_empty());
        for x in [0., 1.] {
            let mut q = rect(x, x + 1., 0.);
            q.reverse();
            edges(&mut pending, [0, 0, 1], &q, 0, false);
        }
        balance(&mut pending, &mut s, None);
        assert!(s.issues.is_empty());
    }

    #[test]
    fn crossings_respect_blockers_and_winding() {
        let a = rect(0., 1., 1.);
        let b = rect(0., 1., 3.);
        let mut s = Stats {
            glass: 2,
            ..Stats::default()
        };
        crossings(
            [0; 3],
            &[a, b],
            &[2, MEDIUM, MEDIUM],
            &[0; 2],
            &atlas(),
            &mut s,
        );
        assert_eq!(s.checked, 2);
        assert_eq!(s.issues[&("glass_sequence", 0, 0)].0, 2);
        s.issues.clear();
        let mut front = a;
        front.reverse();
        crossings(
            [0; 3],
            &[front, b],
            &[2, MEDIUM, MEDIUM],
            &[0; 2],
            &atlas(),
            &mut s,
        );
        crossings(
            [0; 3],
            &[a, rect(0., 1., 2.), b],
            &[3, MEDIUM, 0, MEDIUM],
            &[0; 3],
            &atlas(),
            &mut s,
        );
        assert_eq!(s.checked, 4);
        assert!(s.issues.is_empty());
    }

    #[test]
    fn uv_comparison_follows_vertices() {
        let a = rect(0., 1., 1.);
        let mut b = a;
        b.reverse();
        let mut uv = [0; 16];
        uv[0] = 0.25f32.to_bits();
        uv[14] = uv[0];
        let mut s = Stats::default();
        check_sheets([0; 3], &[a, b], &[2, 0, 0], &uv, &atlas(), &mut s);
        assert!(s.issues.is_empty());
        uv[14] = 0;
        check_sheets([0; 3], &[a, b], &[2, 0, 0], &uv, &atlas(), &mut s);
        check_sheets(
            [0; 3],
            &[a, b],
            &[2, 1 << 25, 1 << 25],
            &uv,
            &atlas(),
            &mut s,
        );
        assert_eq!(s.issues[&("uv_conflict", 0, 0)].0, 1);
        assert_eq!(s.issues[&("uv_sided", 0, 0)].0, 1);
    }
}
