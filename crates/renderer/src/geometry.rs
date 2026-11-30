use super::{Renderer, Result};
use glam::Vec3;
use laser_engine::vulkan::{LightQuad, RayDispatch, RayGeometry};
use mc_rt_surface::DecodeKey;
use std::collections::BTreeSet;

const CUTOUT: u32 = 1 << 24;
const SINGLE_SIDED: u32 = 1 << 25;
pub(super) const TILED: u32 = 1 << 26;
pub(super) const OVERLAY: u32 = 1 << 27;
pub(super) const TRANSLUCENT: u32 = 1 << 28;

type Quad = [[f32; 3]; 4];

/// 按实际两个三角形的面积建立发光面目录，保持与局部 BLAS 相同的面编号。
pub fn quad_lights(points: &[Quad], emission: &[f32], flags: &[u32]) -> Vec<LightQuad> {
    points
        .iter()
        .zip(emission)
        .enumerate()
        .zip(flags)
        .filter_map(|((i, (&vertices, &level)), &flags)| light_quad(i, vertices, level, flags))
        .collect()
}

fn light_quad(index: usize, vertices: Quad, emission: f32, flags: u32) -> Option<LightQuad> {
    if emission <= 0. {
        return None;
    }
    let [a, b, c, d] = vertices.map(Vec3::from);
    let area = 0.5 * ((b - a).cross(c - a).length() + (c - a).cross(d - a).length());
    let power = area * emission;
    (power > 0. && power.is_finite()).then_some(LightQuad {
        vertices,
        quad: index as u32,
        power,
        user_data: flags,
    })
}

struct Face {
    index: usize,
    key: DecodeKey,
    single: bool,
    rule_len: usize,
}

fn visit_faces(
    n: usize,
    words: &[u32],
    cull_back: bool,
    mut visit: impl FnMut(Face),
) -> Result<()> {
    if words.first() != Some(&u32::try_from(n)?) || words.len() < 1 + 9 * n {
        return Err("invalid static quad columns".into());
    }
    let (flags, records) = words[1..].split_at(n);
    let (records, rules) = records.split_at(8 * n);
    let mut last = None;
    for (index, (&flags, uv)) in flags.iter().zip(records.as_chunks::<8>().0).enumerate() {
        let (key, rule_len) = if flags & TILED == 0 {
            (DecodeKey::BLOCK, 0)
        } else {
            let address = uv[0] as usize;
            let overlay = flags & OVERLAY != 0;
            if let Some((previous, decoded)) = last
                && previous == (address, overlay)
            {
                decoded
            } else {
                let decoded = rules
                    .get(address..)
                    .and_then(|rule| DecodeKey::read_tile(rule, overlay))
                    .ok_or("invalid tiled surface UV rule")?;
                last = Some(((address, overlay), decoded));
                decoded
            }
        };
        visit(Face {
            index,
            key,
            single: cull_back && flags & SINGLE_SIDED != 0,
            rule_len,
        });
    }
    Ok(())
}

/// 按实际 quad 引用的规则收集解码键。回放据此创建与生产相同的命中程序。
pub fn static_decode_keys(n: usize, attributes: &[u32]) -> Result<Vec<DecodeKey>> {
    let mut keys = BTreeSet::new();
    visit_faces(n, attributes, false, |face| {
        keys.insert(face.key);
    })?;
    Ok(keys.into_iter().collect())
}

struct Mesh {
    emission: Vec<f32>,
    positions: Vec<Quad>,
    words: Vec<u32>,
    indices: Vec<u32>,
}

// 静态几何已按单面性拆成 BLAS。实例硬件裁背后，单面标志本身不再要求 any-hit。
fn static_opacity_indices(flags: &[u32], single: bool, indices: &mut Vec<u32>) {
    let needs_alpha = |flags: u32| flags & (CUTOUT | TRANSLUCENT) != 0;
    if indices.is_empty() {
        // 纯双面组可直接使用整个 geometry 的透明性。混合组需要逐三角区分。
        if single
            || (flags.iter().any(|&f| needs_alpha(f)) && flags.iter().any(|&f| !needs_alpha(f)))
        {
            indices.reserve(2 * flags.len());
            for &flags in flags {
                indices.extend(
                    [if needs_alpha(flags) {
                        mc_opacity::UNKNOWN
                    } else {
                        mc_opacity::OPAQUE
                    }; 2],
                );
            }
        }
    } else {
        // 组内的双面面无需裁背，单面组由实例裁背，两者的无 alpha 候选都可直接接收。
        for (&flags, pair) in flags.iter().zip(indices.chunks_exact_mut(2)) {
            if !needs_alpha(flags) {
                for index in pair {
                    if *index == mc_opacity::UNKNOWN {
                        *index = mc_opacity::OPAQUE;
                    }
                }
            }
        }
    }
}

impl Mesh {
    fn lights(&self) -> Vec<LightQuad> {
        let n = self.positions.len();
        let (records, rules) = self.words[1 + n..].split_at(8 * n);
        self.positions
            .iter()
            .enumerate()
            .filter_map(|(i, &quad)| {
                let mut gain = self.emission.get(i).copied().unwrap_or(0.);
                if self.words[1 + i] & (TILED | OVERLAY) == TILED | OVERLAY {
                    let header = records[8 * i] as usize;
                    let top = rules[header + 1] >> 24;
                    if top != 0 {
                        gain = gain.max(((top - 1) as f32 / 15.).powi(2));
                    }
                }
                light_quad(i, quad, gain, self.words[1 + i])
            })
            .collect()
    }
    // 一个命中记录内保留原图元顺序，压紧属性列，只复制该组使用的规则。
    fn select(&self, faces: &[Face]) -> Self {
        let n = self.positions.len();
        let (records, rules) = self.words[1 + n..].split_at(8 * n);
        let mut positions = Vec::with_capacity(faces.len());
        let mut words = Vec::with_capacity(1 + 9 * faces.len());
        let mut indices = Vec::new();
        let mut emission = Vec::new();
        words.push(faces.len() as u32);
        for face in faces {
            let i = face.index;
            positions.push(self.positions[i]);
            words.push(self.words[1 + i]);
            if !self.indices.is_empty() {
                indices.extend_from_slice(&self.indices[2 * i..2 * i + 2]);
            }
            if !self.emission.is_empty() {
                emission.push(self.emission[i]);
            }
        }
        let mut table = Vec::new();
        let mut last = None;
        for face in faces {
            let uv = &records[8 * face.index..8 * face.index + 8];
            if face.rule_len == 0 {
                words.extend_from_slice(uv);
                continue;
            }
            let address = uv[0] as usize;
            let local = match last {
                Some((previous, local)) if previous == address => local,
                _ => {
                    let local = table.len() as u32;
                    table.extend_from_slice(&rules[address..address + face.rule_len]);
                    last = Some((address, local));
                    local
                }
            };
            words.push(local);
            words.extend_from_slice(&uv[1..]);
        }
        words.extend(table);
        Self {
            emission,
            positions,
            words,
            indices,
        }
    }

    fn build(mut self, mode: Renderer, gpu: &mut RayDispatch, face: &Face) -> Result<RayGeometry> {
        let n = self.positions.len();
        let lights = if mode == Renderer::RealtimePt {
            self.lights()
        } else {
            Vec::new()
        };
        let single = face.single;
        let flags = &self.words[1..=n];
        let opaque = mode.opaque_quads(flags);
        if gpu.micromap_limits().is_some() {
            static_opacity_indices(flags, single, &mut self.indices);
        }
        let words = if face.key == DecodeKey::tiled(mc_rt_surface::UvRule::RECTANGLE, None) {
            // 固定矩形直接存展开的规则。任意光照查询通过首字最高位识别该 GPU 布局。
            let (uvs, rules) = self.words[1 + n..].split_at(8 * n);
            let mut packed =
                Vec::with_capacity(1 + (6 + if mode == Renderer::RealtimePt { 13 } else { 0 }) * n);
            packed.push(n as u32 | 0x80000000);
            for (&flags, uv) in flags.iter().zip(uvs.chunks_exact(8)) {
                let rule = &rules[uv[0] as usize..];
                packed.extend([flags, rule[1], uv[1], uv[2], rule[2], rule[3]]);
            }
            if mode == Renderer::RealtimePt {
                for (i, point) in self.positions.iter().enumerate() {
                    packed.extend_from_slice(bytemuck::cast_slice(point));
                    packed.push(self.emission.get(i).copied().unwrap_or(0.).to_bits());
                }
            }
            packed
        } else {
            mode.quad_attributes(&self.positions, self.words, &self.emission)?
        };
        let data = bytemuck::cast_slice(&words);
        let id = if self.indices.is_empty() {
            gpu.build_quads_with_opacity(&self.positions, data, opaque)?
        } else {
            gpu.build_quads_with_micromap_sided(&self.positions, data, &self.indices, single)?
        };
        if !lights.is_empty()
            && let Err(e) = gpu.set_geometry_lights(id, &lights)
        {
            gpu.release_geometry(id)?;
            return Err(e.into());
        }
        Ok(id)
    }
}

/// 按解码键、OMM 单面裁背要求分组，同一 BLAS 的所有图元使用同一个 SBT 记录。
/// `keys` 按升序对应当前管线的命中记录。失败时释放本次创建的全部几何。
pub fn build_static_quads(
    mode: Renderer,
    gpu: &mut RayDispatch,
    keys: &[DecodeKey],
    positions: Vec<Quad>,
    attributes: Vec<u32>,
    indices: Vec<u32>,
    emission: Vec<f32>,
) -> Result<Vec<RayGeometry>> {
    let n = positions.len();
    if !emission.is_empty()
        && (emission.len() != n || emission.iter().any(|l| !l.is_finite() || *l < 0.))
    {
        return Err("invalid quad emission".into());
    }
    if !indices.is_empty() && indices.len() != 2 * n {
        return Err("invalid static quad opacity indices".into());
    }
    let mut faces = Vec::with_capacity(n);
    visit_faces(n, &attributes, gpu.micromap_limits().is_some(), |face| {
        faces.push(face)
    })?;
    faces.sort_by_key(|f| (f.key, f.single));
    let mut mesh = Some(Mesh {
        emission,
        positions,
        words: attributes,
        indices,
    });
    let mut geometries = Vec::new();
    let result = (|| -> Result<()> {
        for group in faces.chunk_by(|a, b| a.key == b.key && a.single == b.single) {
            let record = keys
                .binary_search(&group[0].key)
                .map_err(|_| format!("unregistered terrain decode key {:?}", group[0].key))?;
            let selected = if group.len() == n {
                mesh.take().unwrap()
            } else {
                mesh.as_ref().unwrap().select(group)
            };
            let id = selected.build(mode, gpu, &group[0])?;
            geometries.push(id);
            gpu.set_geometry_hit_record(id, record.try_into()?)?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        for id in geometries {
            gpu.release_geometry(id)?;
        }
        return Err(error);
    }
    Ok(geometries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_rt_surface::UvRule;

    #[test]
    fn static_opacity_preserves_maps_and_only_invokes_any_hit_for_unknown_alpha() {
        use mc_opacity::{OPAQUE, TRANSPARENT, UNKNOWN};
        let mut indices = vec![UNKNOWN, 7, TRANSPARENT, OPAQUE, UNKNOWN, UNKNOWN];
        static_opacity_indices(
            &[SINGLE_SIDED, SINGLE_SIDED, SINGLE_SIDED | TRANSLUCENT],
            true,
            &mut indices,
        );
        assert_eq!(indices, [OPAQUE, 7, TRANSPARENT, OPAQUE, UNKNOWN, UNKNOWN]);
        indices.clear();
        static_opacity_indices(&[0, CUTOUT], false, &mut indices);
        assert_eq!(indices, [OPAQUE, OPAQUE, UNKNOWN, UNKNOWN]);
        indices[0] = UNKNOWN;
        static_opacity_indices(&[0, CUTOUT], false, &mut indices);
        assert_eq!(indices, [OPAQUE, OPAQUE, UNKNOWN, UNKNOWN]);
    }

    #[test]
    fn emissive_overlay_registers_both_triangles_of_an_unlit_base() {
        // 规则表含一个顶层和一个底层固定矩形，贴层最大亮度覆盖整个 quad 的采样域。
        let attributes = vec![
            1,
            TILED | OVERLAY,
            0,
            1,
            1,
            0,
            1,
            0,
            0,
            0,
            6,
            16 << 24,
            0,
            2,
            0,
            1,
            0,
            2,
            0,
            1,
        ];
        let mesh = Mesh {
            words: attributes,
            positions: vec![[[0., 0., 0.], [2., 0., 0.], [2., 1., 0.], [0., 1., 0.]]],
            indices: Vec::new(),
            emission: Vec::new(),
        };
        let lights = mesh.lights();
        assert_eq!(lights.len(), 1);
        assert_eq!((lights[0].quad, lights[0].power), (0, 2.0));
    }

    #[test]
    fn split_preserves_winding_micromaps_and_relocates_only_used_rules() {
        let flags = [TILED, 0, TILED | SINGLE_SIDED, TILED];
        let offsets = [0, 0, 4, 4];
        let mut words = vec![4];
        words.extend(flags);
        for address in offsets {
            words.extend([address, 1, 1, 0, 1, 10, 11, 12]);
        }
        words.extend([0, 2, 0, 4, 0, 2, 10, 20]);
        let mesh = Mesh {
            emission: vec![0., 0., 0.25, 1.],
            positions: (0..4).map(|i| [[i as f32; 3]; 4]).collect(),
            indices: (0..8).collect(),
            words,
        };
        let key = DecodeKey::tiled(UvRule::RECTANGLE, None);
        assert_eq!(
            static_decode_keys(4, &mesh.words).unwrap(),
            [DecodeKey::BLOCK, key]
        );
        let mut selected = Vec::new();
        visit_faces(4, &mesh.words, true, |face| {
            if face.single {
                selected.push(face);
            }
        })
        .unwrap();
        let single = mesh.select(&selected);
        assert_eq!(single.positions, [mesh.positions[2]]);
        assert_eq!(single.indices, [4, 5]);
        assert_eq!(single.emission, [0.25]);
        assert_eq!(
            single.words,
            [
                1,
                TILED | SINGLE_SIDED,
                0,
                1,
                1,
                0,
                1,
                10,
                11,
                12,
                0,
                2,
                10,
                20
            ]
        );
    }
}
