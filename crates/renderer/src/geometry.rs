use super::{Renderer, Result};
use laser_engine::vulkan::{RayDispatch, RayGeometry};

const CUTOUT: u32 = 1 << 24;
const SINGLE_SIDED: u32 = 1 << 25;
const TILED: u32 = 1 << 26;
const TRANSLUCENT: u32 = 1 << 28;

type Quad = [[f32; 3]; 4];
struct Mesh {
    positions: Vec<Quad>,
    words: Vec<u32>,
    indices: Vec<u32>,
}

impl Mesh {
    // 每组保留组内图元顺序。矩形规则偏移相对于表首，所以复制规则表即可。
    fn sided_part(&self, single: bool, count: usize) -> Self {
        let n = self.positions.len();
        let uv = 1 + n;
        let rules = uv + 8 * n;
        let mut positions = Vec::with_capacity(count);
        let mut words = Vec::with_capacity(1 + 9 * count);
        words.push(count as u32);
        let mut indices = Vec::new();
        let selected = (0..n).filter(|&i| (self.words[1 + i] & SINGLE_SIDED != 0) == single);
        for i in selected.clone() {
            positions.push(self.positions[i]);
            words.push(self.words[1 + i]);
            if !self.indices.is_empty() {
                indices.extend_from_slice(&self.indices[2 * i..2 * i + 2]);
            }
        }
        for i in selected {
            words.extend_from_slice(&self.words[uv + 8 * i..uv + 8 * i + 8]);
        }
        if words[1..=count].iter().any(|f| f & TILED != 0) {
            words.extend_from_slice(&self.words[rules..]);
        }
        Self {
            positions,
            words,
            indices,
        }
    }
    fn build(mut self, mode: Renderer, gpu: &mut RayDispatch, single: bool) -> Result<RayGeometry> {
        let n = self.positions.len();
        let words = mode.quad_attributes(&self.positions, self.words)?;
        let data = bytemuck::cast_slice(&words);
        let flags = &words[1..=n];
        if single && self.indices.is_empty() {
            for flag in flags {
                let state = if flag & (CUTOUT | TRANSLUCENT) != 0 {
                    mc_opacity::UNKNOWN
                } else {
                    mc_opacity::OPAQUE
                };
                self.indices.extend([state; 2]);
            }
        }
        if self.indices.is_empty() {
            Ok(gpu.build_quads_with_opacity(&self.positions, data, mode.opaque_quads(flags))?)
        } else {
            Ok(gpu.build_quads_with_micromap_sided(&self.positions, data, &self.indices, single)?)
        }
    }
}

/// 从地形或回放的列式 quad 数据构建 BLAS。OMM 模式将单面 quad 放在第二个槽，
/// 由实例硬件裁背；每组独立编号图元并沿用同一组纹理规则。失败时释放已构建的组。
pub fn build_static_quads(
    mode: Renderer,
    gpu: &mut RayDispatch,
    positions: Vec<Quad>,
    attributes: Vec<u32>,
    indices: Vec<u32>,
) -> Result<[Option<RayGeometry>; 2]> {
    let n = positions.len();
    if attributes.first() != Some(&u32::try_from(n)?)
        || attributes.len() < 1 + 9 * n
        || (!indices.is_empty() && indices.len() != 2 * n)
    {
        return Err("invalid static quad columns".into());
    }
    if n == 0 {
        return Ok([None, None]);
    }
    let singles = if gpu.micromap_limits().is_some() {
        attributes[1..=n]
            .iter()
            .filter(|flags| **flags & SINGLE_SIDED != 0)
            .count()
    } else {
        0
    };
    let mesh = Mesh {
        positions,
        words: attributes,
        indices,
    };
    match singles {
        0 => Ok([Some(mesh.build(mode, gpu, false)?), None]),
        count if count == n => Ok([None, Some(mesh.build(mode, gpu, true)?)]),
        _ => {
            let double = mesh
                .sided_part(false, n - singles)
                .build(mode, gpu, false)?;
            match mesh.sided_part(true, singles).build(mode, gpu, true) {
                Ok(single) => Ok([Some(double), Some(single)]),
                Err(error) => {
                    gpu.release_geometry(double)?;
                    Err(error)
                }
            }
        }
    }
}
