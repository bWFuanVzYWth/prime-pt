//! 对照 Minecraft 26.2 FluidRenderer.tesselate 与 FlowingFluid.getFlow。
//! 输出首命中所需的表面与 UV，忽略原版光照和顶点亮度。
use super::{Mesh, Result};
#[derive(Default, Copy, Clone)]
pub(super) struct State {
    pub(super) open: u8,
    pub(super) kind: u32,
    pub(super) amount: u32,
    pub(super) solid: bool,
    pub(super) blocks_flow: bool,
    pub(super) overlay: bool,
    pub(super) cover: [f32; 6],
    pub(super) sprites: [[f32; 4]; 3],
}
fn height(s: &State) -> f32 {
    s.amount as f32 / 9.
}
// FluidRenderer.calculateAverageHeight 对接近满格的同种流体使用十倍权重。
fn corner(center: i32, a: i32, b: i32, diagonal: i32) -> f32 {
    if center == 9 || a == 9 || b == 9 {
        return 1.;
    }
    // 高度单位为九分之一格。整数累加使相邻方块共享角的高度与枚举顺序无关。
    let mut total = 0;
    let mut weight = 0;
    let mut add = |v| {
        if v >= 0 {
            let w = if v >= 8 { 10 } else { 1 };
            total += v * w;
            weight += w;
        }
    };
    if a > 0 || b > 0 {
        if diagonal == 9 {
            return 1.;
        }
        add(diagonal);
    }
    add(center);
    add(b);
    add(a);
    total as f32 / (weight * 9) as f32
}

// 首命中使用标准库三角函数，原版通过 Mth 的近似函数计算 UV 旋转。
fn flow_angle(flow: [f64; 2]) -> Option<f32> {
    (flow != [0.; 2]).then(|| flow[1].atan2(flow[0]) as f32 - std::f32::consts::FRAC_PI_2)
}

fn occluded(s: &State, dir: usize, h: f32) -> bool {
    if dir == 1 && h < 1. {
        return false;
    }
    let cover = s.cover[dir ^ 1];
    cover > 0. && cover >= if dir < 2 { 1. } else { h }
}
// FlowingFluid.getFlow 的水平分量决定顶面 UV，26.3 的阻流标签来自当前快照。
fn horizontal_flow(cells: &[State; 27]) -> [f64; 2] {
    let state = &cells[13];
    let kind = state.kind;
    let get = |x: i32, y: i32, z: i32| &cells[((y + 1) * 9 + (z + 1) * 3 + x + 1) as usize];
    let mut flow = [0f64; 2];
    for (x, z) in [(0, -1), (1, 0), (0, 1), (-1, 0)] {
        let neighbor = get(x, 0, z);
        if neighbor.kind != 0 && neighbor.kind != kind {
            continue;
        }
        let mut h = height(neighbor);
        let mut distance = 0.;
        if h == 0. {
            if !neighbor.blocks_flow {
                let below = get(x, -1, z);
                if below.kind == 0 || below.kind == kind {
                    h = height(below);
                    if h > 0. {
                        distance = height(state) - (h - 0.8888889);
                    }
                }
            }
        } else {
            distance = height(state) - h;
        }
        flow[0] += f64::from(x as f32 * distance);
        flow[1] += f64::from(z as f32 * distance);
    }
    let length = (flow[0] * flow[0] + flow[1] * flow[1]).sqrt();
    if length < 1e-5 {
        flow = [0.; 2];
    } else {
        flow = flow.map(|v| v / length);
    }
    flow
}

pub(super) fn emit(
    cells: &[State; 27],
    origin: [f32; 3],
    rgb: u32,
    emission: u8,
    physical: bool,
    mut wet: Option<(&mut super::interface::Wet, &mut super::interface::Cuts)>,
    out: &mut Mesh,
) -> Result<()> {
    let state = &cells[13];
    if state.kind == 0 {
        return Err("fluid record for dry block");
    }
    let get = |dx: i32, dy: i32, dz: i32| &cells[((dy + 1) * 9 + (dz + 1) * 3 + dx + 1) as usize];
    let directions = [
        [0, -1, 0],
        [0, 1, 0],
        [0, 0, -1],
        [0, 0, 1],
        [-1, 0, 0],
        [1, 0, 0],
    ];
    let neighbors = directions.map(|[x, y, z]| get(x, y, z));
    let kind = state.kind;
    const INSET: f32 = 0.001;
    let mut enabled = std::array::from_fn::<_, 6, _>(|face| {
        neighbors[face].kind != kind && (face == 1 || !occluded(state, face ^ 1, 1.))
    });
    enabled[0] &= !occluded(neighbors[0], 0, 1.);
    let samples = std::array::from_fn::<_, 9, _>(|i| {
        let x = i as i32 % 3 - 1;
        let z = i as i32 / 3 - 1;
        let s = get(x, 0, z);
        if s.kind == kind {
            if get(x, 1, z).kind == kind {
                9
            } else {
                s.amount as i32
            }
        } else if s.solid {
            -1
        } else {
            0
        }
    });
    let flow = horizontal_flow(cells);
    let mut heights = [
        corner(samples[4], samples[1], samples[3], samples[0]),
        corner(samples[4], samples[7], samples[3], samples[6]),
        corner(samples[4], samples[7], samples[5], samples[8]),
        corner(samples[4], samples[1], samples[5], samples[2]),
    ];
    enabled[1] &= !occluded(neighbors[1], 1, heights.into_iter().fold(1., f32::min));
    // 原版分别内缩顶、底和四壁以避开贴花式深度冲突。介质与空气之间没有
    // 竞争面，必须让各方向共享棱线，否则掠射光线可以绕过折射和出射。
    let inset = |dir: usize| {
        if physical && kind == 1 && neighbors[dir].open & (1 << (dir ^ 1)) != 0 {
            0.
        } else {
            INSET
        }
    };
    let bottom = if enabled[0] { inset(0) } else { 0. };

    // 只有水平水面可按矩形精确切开。斜水面保留原来的两组三角形。
    if let Some((w, _)) = &mut wet
        && heights.iter().all(|&h| h == heights[0])
    {
        w.top = heights[0] - if enabled[1] { inset(1) } else { 0. };
        w.bottom = bottom;
    }
    let mut emit = |direction: usize, positions: [[f32; 3]; 4], uv: [[f32; 2]; 4], which: usize| {
        let material = ((direction as u32 + 1) << 5) | if state.kind == 1 { 16 } else { 0 };
        let [u0, v0, u1, v1] = state.sprites[which];
        let points = std::array::from_fn(|i| {
            [
                positions[i][0],
                positions[i][1],
                positions[i][2],
                u0 + uv[i][0] * (u1 - u0),
                v0 + uv[i][1] * (v1 - v0),
            ]
        });
        if let Some((w, cuts)) = &mut wet
            && w.clip(cuts, direction, &points, origin, material, out)
        {
            return;
        }
        if let Some(cell) = super::rectangle::Face::read(&points).and_then(|face| {
            let id = out
                .fluid_uv
                .iter()
                .position(|uv| *uv == face.uv)
                .unwrap_or_else(|| {
                    out.fluid_uv.push(face.uv);
                    out.fluid_uv.len() - 1
                });
            face.cell(
                origin,
                super::rectangle::FLUID | id as u32,
                [u0.to_bits(), v0.to_bits()],
                (rgb & 0xffffff) | material << 24,
                [0; 3],
            )
        }) {
            out.cells.push(cell.with_emission(emission));
        } else {
            out.quad(&points, origin, rgb, material, emission);
        }
    };
    if enabled[1] {
        let top_inset = inset(1);
        for h in &mut heights {
            *h -= top_inset;
        }
        let (uv, sprite) = if let Some(angle) = flow_angle(flow) {
            let (s, c) = angle.sin_cos();
            let (s, c) = (s * 0.25, c * 0.25);
            (
                [
                    [0.5 - c - s, 0.5 - c + s],
                    [0.5 - c + s, 0.5 + c + s],
                    [0.5 + c + s, 0.5 + c - s],
                    [0.5 + c - s, 0.5 - c - s],
                ],
                1,
            )
        } else {
            ([[0., 0.], [0., 1.], [1., 1.], [1., 0.]], 0)
        };
        emit(
            1,
            [
                [0., heights[0], 0.],
                [0., heights[1], 1.],
                [1., heights[2], 1.],
                [1., heights[3], 0.],
            ],
            uv,
            sprite,
        );
    }
    if enabled[0] {
        emit(
            0,
            [
                [0., bottom, 0.],
                [1., bottom, 0.],
                [1., bottom, 1.],
                [0., bottom, 1.],
            ],
            [[0., 0.], [1., 0.], [1., 1.], [0., 1.]],
            0,
        );
    }
    for (direction, a, b, x0, z0, x1, z1) in [
        (2, 0, 3, 0., 0., 1., 0.),
        (3, 2, 1, 1., 1., 0., 1.),
        (4, 1, 0, 0., 1., 0., 0.),
        (5, 3, 2, 1., 0., 1., 1.),
    ] {
        let (ha, hb) = (heights[a], heights[b]);
        if !enabled[direction] || occluded(neighbors[direction], direction, ha.max(hb)) {
            continue;
        }
        let overlay = state.sprites[2] != [0.; 4] && neighbors[direction].overlay;
        let sprite = if overlay { 2 } else { 1 };
        let [dx, _, dz] = directions[direction];
        let side_inset = inset(direction);
        let dx = dx as f32 * side_inset;
        let dz = dz as f32 * side_inset;
        emit(
            direction,
            [
                [x0 - dx, ha, z0 - dz],
                [x1 - dx, hb, z1 - dz],
                [x1 - dx, bottom, z1 - dz],
                [x0 - dx, bottom, z0 - dz],
            ],
            [
                [0., (1. - ha) * 0.5],
                [0.5, (1. - hb) * 0.5],
                [0.5, 0.5],
                [0., 0.5],
            ],
            sprite,
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn water_in_air_has_shared_edges_only_in_physical_mode() {
        let mut cells = [State {
            open: 63,
            ..State::default()
        }; 27];
        cells[13] = State {
            kind: 1,
            amount: 8,
            sprites: [[0., 0., 1., 1.]; 3],
            ..State::default()
        };
        for physical in [true, false] {
            let mut mesh = Mesh::default();
            emit(&cells, [0.; 3], 0xffffff, 0, physical, None, &mut mesh).unwrap();
            let mut batch = crate::VirtualSection::default();
            batch.replace(0, mesh);
            let mut terrain = crate::Terrain::default();
            terrain.rules.atlas_size = [16, 16];
            let (quads, ..) =
                batch.pack_over(None, &terrain, &mut crate::RectanglePacker::default());
            assert_eq!(quads.len(), 6);
            let edges: Vec<_> = quads
                .iter()
                .flat_map(|q| (0..4).map(move |k| (q[k], q[(k + 1) % 4])))
                .collect();
            assert_eq!(
                edges.iter().all(|&(a, b)| edges.contains(&(b, a))),
                physical
            );
        }
    }
}
