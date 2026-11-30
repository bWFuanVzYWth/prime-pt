//! Minecraft 最近点采样与 0.5 alpha 裁切使用的 opacity micromap 模板。
//! 模板在资源代准备时生成，BLAS 可按三角形引用同一个模板。已知微三角覆盖保证其
//! 内部的判定与纹理一致。恰在纹素边界上的射线采用 Vulkan 微三角的边界归属。
#![forbid(unsafe_code)]

mod atlas;
mod bird;

use atlas::{ANIMATED, Atlas, CLEAR, MIXED, SOLID};
use std::collections::BTreeMap;

/// Vulkan 定义的三个特殊索引，分别表示全透明、全不透明和交给 any-hit。
pub const TRANSPARENT: u32 = (-1i32) as u32;
pub const OPAQUE: u32 = (-2i32) as u32;
pub const UNKNOWN: u32 = (-4i32) as u32;
/// 叶面模板的最大边长（方块）。16 像素的叶纹在最大模板上需要六级细分。
pub const MAX_REPEAT: u32 = 4;

/// 两个索引按 012、023 顺序排列。exact 为真时可以省略 alpha 测试，裁背仍由调用方负责。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Coverage {
    pub indices: [u32; 2],
    pub exact: bool,
}

impl Default for Coverage {
    fn default() -> Self {
        Self {
            indices: [UNKNOWN; 2],
            exact: false,
        }
    }
}

/// 可直接交给 Vulkan 的 bird 序、LSB 优先的二态或四态数据。
pub struct Map {
    pub level: u16,
    pub four_state: bool,
    pub data: Vec<u8>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    uv: [[u32; 2]; 4],
    repeat: u32,
    single_sided: bool,
    limits: [u32; 2],
}

/// 一个资源代内不可变的 alpha 帧包络与已烘焙的模板。重载时整体替换。
pub struct Catalog {
    atlas: Atlas,
    maps: Vec<Map>,
    prepared: BTreeMap<Key, Coverage>,
}

impl Catalog {
    /// 从游戏捕获的逐 sprite、逐纹素跨帧裁切结果建立资源代。
    pub fn from_packet(extent: [u32; 2], packet: &[u8]) -> Result<Self, &'static str> {
        Ok(Self::new(Atlas::packet(extent, packet)?))
    }
    /// 从回放快照的静态 RGBA8 图集建立资源代。
    pub fn from_rgba(extent: [u32; 2], rgba: &[u8]) -> Result<Self, &'static str> {
        Ok(Self::new(Atlas::rgba(extent, rgba)?))
    }
    fn new(atlas: Atlas) -> Self {
        Self {
            atlas,
            maps: Vec::new(),
            prepared: BTreeMap::new(),
        }
    }
    /// 查询精确覆盖整张 sprite 的矩形在全部动画帧上的 alpha 界。
    /// 返回 (min << 8) | ((255 - max) << 16)，未记录或跨 sprite 的矩形返回零。
    pub fn rectangle_alpha_bounds(&self, a: u32, c: u32) -> u32 {
        let lo = (a & 65535).min(c & 65535) | ((a >> 16).min(c >> 16) << 16);
        let hi = (a & 65535).max(c & 65535) | ((a >> 16).max(c >> 16) << 16);
        self.atlas
            .sprite_bounds
            .get(&[lo, hi])
            .copied()
            .unwrap_or(0)
    }
    /// 返回按索引排列的 Vulkan 模板，特殊索引无需占用目录。
    pub fn maps(&self) -> &[Map] {
        &self.maps
    }

    /// 按 BLAS 顶点顺序准备两张图，limits 为设备的二态、四态细分上限。
    /// repeat>1 的每个格子共享同一仿射 UV 投影，跨格的 microtriangle 保留软件判定。
    pub fn prepare(
        &mut self,
        uv: [[f32; 2]; 4],
        repeat: u32,
        single_sided: bool,
        limits: [u32; 2],
    ) -> Coverage {
        if !repeat.is_power_of_two()
            || repeat > MAX_REPEAT
            || uv.iter().flatten().any(|v| !v.is_finite())
        {
            return Coverage::default();
        }
        let key = Key {
            uv: uv.map(|p| p.map(f32::to_bits)),
            repeat,
            single_sided,
            limits,
        };
        if let Some(&found) = self.prepared.get(&key) {
            return found;
        }
        let points = uv.map(|p| {
            std::array::from_fn(|axis| f64::from(p[axis]) * f64::from(self.atlas.extent[axis]))
        });
        // 超过 shader 中 int2 安全寻址范围的输入交回软件。普通越界 UV 使用 atlas 边缘夹取。
        if points
            .iter()
            .flatten()
            .any(|v| v.abs() >= f64::from(i32::MAX) / 2.)
        {
            return Coverage::default();
        }
        let quad = Projection::new(points, repeat);
        let mut coverage = Coverage {
            indices: [UNKNOWN; 2],
            exact: true,
        };
        if repeat == 1 || quad.affine() {
            for (tri, slot) in coverage.indices.iter_mut().enumerate() {
                let (map, exact) = self.triangle(&quad, tri, single_sided, limits);
                *slot = map;
                coverage.exact &= exact;
            }
        } else {
            coverage.exact = false;
        }
        self.prepared.insert(key, coverage);
        coverage
    }

    fn triangle(
        &mut self,
        quad: &Projection,
        tri: usize,
        single_sided: bool,
        limits: [u32; 2],
    ) -> (u32, bool) {
        let tile = quad.vertices(tri);
        let aligned = quad.aligned()
            && quad.uv.iter().all(|point| {
                (0..2).all(|axis| (0.0..=f64::from(self.atlas.extent[axis])).contains(&point[axis]))
            });
        let state = self.area(
            if quad.repeat == 1 {
                &tile[..]
            } else {
                &quad.uv[..]
            },
            aligned,
        );
        if state & MIXED == CLEAR {
            return (TRANSPARENT, true);
        }
        if state & MIXED == SOLID {
            return (if single_sided { UNKNOWN } else { OPAQUE }, true);
        }
        let expected_level = u32::BITS - quad.span.saturating_sub(1).leading_zeros();
        let binary = aligned
            && !single_sided
            && state & ANIMATED == 0
            && expected_level <= limits[0]
            && expected_level <= 12;
        let level = if binary {
            expected_level
        } else {
            expected_level.min(limits[1]).min(8)
        };
        let side = 1 << level;
        let texel_grid = aligned && expected_level <= level;
        let bits = if binary { 1 } else { 2 };
        let mut data = vec![0u8; ((side * side) as usize * bits).div_ceil(8)];
        let mut exact = true;
        let mut offset = 0;
        let mut uniform = None;
        bird::visit(
            level as u16,
            [[0, 0], [side, 0], [0, side]],
            &mut |vertices| {
                let state = if texel_grid {
                    let [a, b, c] = vertices;
                    let u = a[0] + b[0] + c[0];
                    let v = a[1] + b[1] + c[1];
                    let xy = if tri == 0 { [u + v, v] } else { [u, u + v] };
                    let pixel = quad.grid_texel(xy, 3 * side);
                    self.atlas.texel(pixel) & MIXED
                } else {
                    quad.project(tri, vertices, side)
                        .map_or(MIXED, |uv| self.area(&uv, aligned) & MIXED)
                };
                let code = match state {
                    CLEAR => 0u8,
                    SOLID if !single_sided => 1,
                    SOLID => 3,
                    _ => {
                        exact = false;
                        3
                    }
                };
                // 准入二态的静态网格，每个微三角内部只覆盖一个已知纹素。
                data[offset / 8] |= (code & ((1 << bits) - 1)) << (offset % 8);
                offset += bits;
                uniform = Some(match uniform {
                    None => code,
                    Some(previous) if previous == code => code,
                    _ => 4,
                });
            },
        );
        debug_assert!(!binary || exact);
        match uniform {
            Some(0) => (TRANSPARENT, true),
            Some(1) => (OPAQUE, true),
            Some(3) => (UNKNOWN, exact),
            _ => {
                let id = self.maps.len() as u32;
                self.maps.push(Map {
                    level: level as u16,
                    four_state: !binary,
                    data,
                });
                (id, exact)
            }
        }
    }

    fn area(&self, points: &[[f64; 2]], aligned: bool) -> u8 {
        let mut lo = [0i32; 2];
        let mut hi = [0i32; 2];
        for axis in 0..2 {
            let min = points.iter().map(|p| p[axis]).fold(f64::INFINITY, f64::min);
            let max = points
                .iter()
                .map(|p| p[axis])
                .fold(f64::NEG_INFINITY, f64::max);
            // 亚像素投影须包含 shader 中 float32 插值可能跨过的纹素边缘。
            let pad = if aligned {
                0.0
            } else {
                8.0 * f64::from(f32::EPSILON) * f64::from(self.atlas.extent[axis])
            };
            lo[axis] = (min - pad).floor() as i32;
            hi[axis] = if max == min && aligned {
                lo[axis]
            } else {
                (max + pad).ceil() as i32 - 1
            };
        }
        self.atlas.footprint(lo, hi)
    }
}

struct Projection {
    uv: [[f64; 2]; 4],
    repeat: u32,
    span: u32,
}

impl Projection {
    fn new(uv: [[f64; 2]; 4], repeat: u32) -> Self {
        let span = (0..2)
            .map(|i| {
                let lo = uv.iter().map(|p| p[i]).fold(f64::INFINITY, f64::min);
                let hi = uv.iter().map(|p| p[i]).fold(f64::NEG_INFINITY, f64::max);
                ((hi - lo).ceil() as u32).saturating_mul(repeat)
            })
            .max()
            .unwrap();
        Self { uv, repeat, span }
    }
    fn affine(&self) -> bool {
        let [a, b, c, d] = self.uv;
        (0..2).all(|i| b[i] - a[i] == c[i] - d[i])
    }
    fn aligned(&self) -> bool {
        let [a, b, c, d] = self.uv;
        let rect =
            (b == [a[0], c[1]] && d == [c[0], a[1]]) || (b == [c[0], a[1]] && d == [a[0], c[1]]);
        rect && (0..2).all(|i| {
            a[i].fract() == 0.
                && c[i].fract() == 0.
                && ((c[i] - a[i]).abs() as u32).is_power_of_two()
        })
    }
    fn vertices(&self, tri: usize) -> [[f64; 2]; 3] {
        [self.uv[0], self.uv[1 + tri], self.uv[2 + tri]]
    }
    // 轴向投影与微三角网格均为二次幂，纹素边界总在微三角边上。
    // 此时重心定位给出整个内部唯一的纹素，无需再检查三个顶点的包围盒。
    fn grid_texel(&self, xy: [u32; 2], denominator: u32) -> [usize; 2] {
        let [a, b, c, _] = self.uv;
        let swapped = usize::from(a[0] == b[0]);
        std::array::from_fn(|axis| {
            let start = a[axis] as u32;
            let end = c[axis] as u32;
            let local = (xy[axis ^ swapped] * self.repeat) % denominator;
            let offset = local * start.abs_diff(end) / denominator;
            (if end > start {
                start + offset
            } else {
                start - 1 - offset
            }) as usize
        })
    }
    fn project(&self, tri: usize, vertices: bird::Triangle, side: u32) -> Option<[[f64; 2]; 3]> {
        let den = f64::from(side);
        if self.repeat == 1 {
            let [a, b, c] = self.vertices(tri);
            return Some(vertices.map(|[x, y]| {
                std::array::from_fn(|i| {
                    a[i] + ((b[i] - a[i]) * f64::from(x) + (c[i] - a[i]) * f64::from(y)) / den
                })
            }));
        }
        let points = vertices.map(|[x, y]| {
            if tri == 0 {
                [(x + y) * self.repeat, y * self.repeat]
            } else {
                [x * self.repeat, (x + y) * self.repeat]
            }
        });
        let anchor: [u32; 2] =
            std::array::from_fn(|i| points.iter().map(|p| p[i]).min().unwrap() / side * side);
        if points
            .iter()
            .any(|p| (0..2).any(|i| p[i] - anchor[i] > side))
        {
            return None;
        }
        let [a, b, _, d] = self.uv;
        Some(points.map(|p| {
            std::array::from_fn(|i| {
                a[i] + ((b[i] - a[i]) * f64::from(p[0] - anchor[0])
                    + (d[i] - a[i]) * f64::from(p[1] - anchor[1]))
                    / den
            })
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UV: [[f32; 2]; 4] = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]];
    const LIMITS: [u32; 2] = [12; 2];

    fn atlas(states: &[u8], animated: bool) -> Catalog {
        let mut packet = Vec::new();
        for value in [0u32, 0, 2, 2, u32::from(animated)] {
            packet.extend(value.to_le_bytes());
        }
        packet.extend(states);
        Catalog::from_packet([2, 2], &packet).unwrap()
    }

    #[test]
    fn sprite_alpha_bounds_require_exact_rectangle_and_support_legacy_packets() {
        let bounds = (102 << 8) | ((255 - 163) << 16);
        let corner = (2 << 16) | 2;
        let mut packet: Vec<_> = [0u32, 0, 2, 2, bounds | 1]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        packet.extend([CLEAR, SOLID, MIXED, SOLID]);
        let c = Catalog::from_packet([4, 4], &packet).unwrap();
        assert_eq!(c.rectangle_alpha_bounds(corner, 0), bounds);
        assert_eq!(c.rectangle_alpha_bounds(2, 2 << 16), bounds);
        assert_eq!(c.rectangle_alpha_bounds(0, corner - 1), 0);
        assert_eq!(
            atlas(&[SOLID; 4], true).rectangle_alpha_bounds(0, corner),
            0
        );
    }

    #[test]
    fn static_cutout_matches_vulkan_bird_order_for_both_base_triangles() {
        let mut atlas = atlas(&[CLEAR, SOLID, CLEAR, SOLID], false);
        let coverage = atlas.prepare(UV, 1, false, LIMITS);
        assert!(coverage.exact);
        assert_eq!(coverage.indices, [0, 1]);
        assert_eq!(atlas.maps()[0].data, [0b1110]);
        assert_eq!(atlas.maps()[1].data, [0b0100]);
        assert!(atlas.maps().iter().all(|m| m.level == 1 && !m.four_state));
        assert_eq!(atlas.prepare(UV, 1, false, LIMITS), coverage);
        assert_eq!(atlas.maps().len(), 2);
    }

    #[test]
    fn square_templates_keep_rotated_tile_coverage_and_coplanar_backfaces() {
        let mut atlas = atlas(&[CLEAR, SOLID, CLEAR, SOLID], false);
        let uv = [UV[1], UV[2], UV[3], UV[0]];
        let coverage = atlas.prepare(uv, 4, true, LIMITS);
        assert!(coverage.exact);
        for (tri, index) in coverage.indices.into_iter().enumerate() {
            let map = &atlas.maps()[index as usize];
            assert_eq!((map.level, map.four_state), (3, true));
            let mut index = 0;
            bird::visit(3, [[0, 0], [8, 0], [0, 8]], &mut |vertices| {
                let [a, b, c] = vertices;
                let v = a[1] + b[1] + c[1];
                let y = if tri == 0 { v } else { a[0] + b[0] + c[0] + v };
                // UV 旋转后，世界面格内的下半区采样图集右列。
                let expected = if y % 6 < 3 { 3 } else { 0 };
                assert_eq!((map.data[index / 4] >> (2 * (index % 4))) & 3, expected);
                index += 1;
            });
        }
    }

    #[test]
    fn animated_frames_and_fractional_footprints_only_certify_unanimous_texels() {
        let mut animation = atlas(&[MIXED, SOLID, CLEAR, SOLID], true);
        let coverage = animation.prepare(UV, 1, false, LIMITS);
        assert!(!coverage.exact);
        // 第一个微三角跨帧变化，后三个落在恒定不透明的右列。
        assert_eq!(
            animation.maps()[coverage.indices[0] as usize].data,
            [0b01_01_01_11]
        );
        assert!(animation.maps().iter().all(|m| m.four_state));

        let mut still = atlas(&[CLEAR, SOLID, CLEAR, SOLID], false);
        let mut offset = UV;
        offset[0][0] = 0.125;
        let coverage = still.prepare(offset, 1, false, LIMITS);
        assert!(!coverage.exact);
        assert!(still.maps().iter().all(|m| m.four_state));
    }
}
