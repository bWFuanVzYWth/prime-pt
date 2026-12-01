//! 一个世界网格对齐的 4×4×4 section BLAS 发布单位。
use super::Mesh;
use serde::{Deserialize, Serialize};

#[derive(Default, PartialEq, Serialize, Deserialize)]
pub(super) enum Section {
    #[default]
    Unavailable,
    Empty,
    Geometry(Box<Mesh>),
}

/// 保留组成批次的各 section 网格。静态可见面合批打包，渲染器按材质键分组构建 BLAS。空批次无需 TLAS 槽。
#[derive(PartialEq)]
pub struct VirtualSection {
    pub(super) sections: [Section; 64],
}
impl Default for VirtualSection {
    fn default() -> Self {
        Self {
            sections: std::array::from_fn(|_| Section::Unavailable),
        }
    }
}
impl VirtualSection {
    /// 在同一资源代内比较本次捕获的槽；未捕获的槽继续使用已发布版本。
    pub fn matches_previous(&self, previous: &Self) -> bool {
        self.sections
            .iter()
            .zip(&previous.sections)
            .all(|(next, old)| match (next, old) {
                (Section::Unavailable, _) | (Section::Empty, Section::Empty) => true,
                (Section::Geometry(a), Section::Geometry(b)) => a.as_ref() == b.as_ref(),
                _ => false,
            })
    }
    pub(crate) fn replace(&mut self, slot: usize, mesh: Mesh) {
        self.sections[slot] = if mesh.positions.is_empty() && mesh.cells.is_empty() {
            Section::Empty
        } else {
            Section::Geometry(Box::new(mesh))
        };
    }
    /// 替换正式发布时，从旧批次移入未重新捕获的槽。显式捕获为空的槽保留为空。
    /// 调用前须已结束旧 CPU 网格的读取。此操作不分配，也不访问 GPU。
    pub fn inherit_unchanged(&mut self, previous: &mut Self) {
        for (next, old) in self.sections.iter_mut().zip(&mut previous.sections) {
            if matches!(next, Section::Unavailable) {
                *next = std::mem::take(old);
            }
        }
    }
    /// 在整个 64³ 发布单位内合并共面格子，未更新的槽从上一版借用。
    /// GPU 属性依次为数量、颜色与标志、每面八字的 UV 或矩形描述、共享 UV 规则。
    /// 第三列按三角形顺序索引 OMM，第四列为底层各面的线性发光强度，全暗时为空。
    pub fn pack_over(
        &self,
        previous: Option<&Self>,
        catalog: &super::Terrain,
        packer: &mut super::RectanglePacker,
    ) -> (Vec<[[f32; 3]; 4]>, Vec<u32>, Vec<u32>, Vec<f32>) {
        let meshes = self
            .sections
            .iter()
            .enumerate()
            .filter_map(|(index, next)| {
                let section = match next {
                    Section::Unavailable => &previous?.sections[index],
                    captured => captured,
                };
                match section {
                    Section::Geometry(mesh) => Some(mesh),
                    _ => None,
                }
            });
        let mut merged = Mesh::default();
        let world = meshes.clone().next().map_or([0; 3], |m| m.world);
        let extra = packer.merge(
            meshes.clone().map(Box::as_ref),
            &catalog.rules,
            world,
            &mut merged,
        );
        let meshes = meshes.map(Box::as_ref).chain(std::iter::once(&merged));
        let count: usize = meshes.clone().map(|mesh| mesh.positions.len()).sum();
        let mut vertices = Vec::with_capacity(count);
        let mut emission = Vec::new();
        let emits = meshes
            .clone()
            .any(|mesh| mesh.emission.iter().any(|&level| level > 0));
        if emits {
            emission.reserve_exact(count);
        }
        let mut attributes = Vec::with_capacity(1 + count * 9);
        attributes.push(count as u32);
        let has_maps = meshes.clone().any(|mesh| !mesh.opacity.is_empty());
        let mut indices = if has_maps {
            Vec::with_capacity(count * 2)
        } else {
            Vec::new()
        };
        for mesh in meshes.clone() {
            if has_maps {
                let base = indices.len();
                for flags in &mesh.colors {
                    indices.extend([super::opacity::plain_index(flags >> 24); 2]);
                }
                for &(quad, pair) in &mesh.opacity {
                    indices[base + 2 * quad..base + 2 * quad + 2].copy_from_slice(&pair);
                }
            }
            vertices.extend_from_slice(&mesh.positions);
            if emits {
                emission.extend(
                    mesh.emission
                        .iter()
                        .map(|&level| super::Terrain::emission_strength(level)),
                );
            }
            attributes.extend_from_slice(&mesh.colors);
        }
        for mesh in meshes {
            attributes.extend_from_slice(bytemuck::cast_slice(&mesh.uv));
        }
        attributes.extend(extra);
        (vertices, attributes, indices, emission)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_compares_only_captured_slots_and_preserves_packed_uv_bits() {
        fn mesh(uv: u32, emission: u8) -> Mesh {
            let mut m = Mesh::default();
            m.quad(
                &[[0., 0., 0., f32::from_bits(uv), 0.]; 4],
                [0.; 3],
                1,
                0,
                emission,
            );
            m
        }
        let packed = 0x7fc0_1234;
        let mut published = VirtualSection::default();
        published.replace(0, mesh(packed, 0));
        published.replace(62, Mesh::default());
        published.replace(63, mesh(packed, 7));
        let mut capture = VirtualSection::default();
        capture.replace(62, Mesh::default());
        capture.replace(63, mesh(packed, 7));
        assert!(capture.matches_previous(&published));
        capture.replace(63, mesh(packed ^ 1, 7));
        assert!(!capture.matches_previous(&published));
        capture.replace(63, mesh(packed, 6));
        assert!(!capture.matches_previous(&published));
        capture.replace(63, Mesh::default());
        assert!(!capture.matches_previous(&published));
    }

    #[test]
    fn partial_refresh_preserves_other_meshes_and_published_version() {
        let catalog = super::super::Terrain::default();
        let mut packer = super::super::RectanglePacker::default();
        let mut batch = VirtualSection::default();
        for slot in [0, 63] {
            let mut mesh = Mesh::default();
            let points =
                std::array::from_fn(|i| [slot as f32, i as f32, 0., i as f32, slot as f32]);
            mesh.quad(&points, [0.; 3], 0xff0000, 1, 15);
            batch.replace(slot, mesh);
        }
        let mut next = VirtualSection::default();
        crate::Terrain::default()
            .apply(bytemuck::cast_slice(&[0u32, 0, 0, 0, 0, 0]), &mut next, 1)
            .unwrap();
        assert_eq!(batch.pack_over(None, &catalog, &mut packer).0.len(), 2);
        let (positions, words, indices, emission) =
            next.pack_over(Some(&batch), &catalog, &mut packer);
        next.inherit_unchanged(&mut batch);
        assert_eq!(
            next.pack_over(None, &catalog, &mut packer),
            (positions.clone(), words.clone(), indices, emission)
        );
        assert_eq!(batch.pack_over(None, &catalog, &mut packer).0.len(), 1);
        assert_eq!(positions.len(), 1);
        assert_eq!(positions[0].map(|v| v[1]), [0., 1., 2., 3.]);
        assert_eq!(&words[..2], &[1, 0x01ff0000]);
        let uv: &[f32] = bytemuck::cast_slice(&words[2..]);
        assert_eq!(uv, &[0., 63., 1., 63., 2., 63., 3., 63.]);
    }
}
