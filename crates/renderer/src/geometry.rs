use super::{Renderer, Result};
use laser_engine::vulkan::{RayDispatch, RayGeometry};
use mc_rt_surface::DecodeKey;
use std::collections::BTreeSet;

const CUTOUT: u32 = 1 << 24;
const SINGLE_SIDED: u32 = 1 << 25;
const TILED: u32 = 1 << 26;
const OVERLAY: u32 = 1 << 27;
const TRANSLUCENT: u32 = 1 << 28;

type Quad = [[f32; 3]; 4];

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
    positions: Vec<Quad>,
    words: Vec<u32>,
    indices: Vec<u32>,
}

impl Mesh {
    // 一个命中记录内保留原图元顺序，压紧属性列，只复制该组使用的规则。
    fn select(&self, faces: &[Face]) -> Self {
        let n = self.positions.len();
        let (records, rules) = self.words[1 + n..].split_at(8 * n);
        let mut positions = Vec::with_capacity(faces.len());
        let mut words = Vec::with_capacity(1 + 9 * faces.len());
        let mut indices = Vec::new();
        words.push(faces.len() as u32);
        for face in faces {
            let i = face.index;
            positions.push(self.positions[i]);
            words.push(self.words[1 + i]);
            if !self.indices.is_empty() {
                indices.extend_from_slice(&self.indices[2 * i..2 * i + 2]);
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

/// 按解码键、OMM 单面裁背要求分组，同一 BLAS 的所有图元使用同一个 SBT 记录。
/// `keys` 按升序对应当前管线的命中记录。失败时释放本次创建的全部几何。
pub fn build_static_quads(
    mode: Renderer,
    gpu: &mut RayDispatch,
    keys: &[DecodeKey],
    positions: Vec<Quad>,
    attributes: Vec<u32>,
    indices: Vec<u32>,
) -> Result<Vec<RayGeometry>> {
    let n = positions.len();
    if !indices.is_empty() && indices.len() != 2 * n {
        return Err("invalid static quad opacity indices".into());
    }
    let mut faces = Vec::with_capacity(n);
    visit_faces(n, &attributes, gpu.micromap_limits().is_some(), |face| {
        faces.push(face)
    })?;
    faces.sort_by_key(|f| (f.key, f.single));
    let mut mesh = Some(Mesh {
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
            let id = selected.build(mode, gpu, group[0].single)?;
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
