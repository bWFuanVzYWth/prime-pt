//! 一个世界网格对齐的 4×4×4 section BLAS 发布单位。
use super::Mesh;

#[derive(Default)]
enum Section {
    #[default]
    Unavailable,
    Empty,
    Geometry(Box<Mesh>),
}

/// 保留组成批次的各 section 网格。所有静态可见面合成一个 BLAS，空批次无需 TLAS 槽。
pub struct VirtualSection {
    sections: [Section; 64],
}
impl Default for VirtualSection {
    fn default() -> Self {
        Self {
            sections: std::array::from_fn(|_| Section::Unavailable),
        }
    }
}
impl VirtualSection {
    pub(crate) fn replace(&mut self, slot: usize, mesh: Mesh) {
        self.sections[slot] = if mesh.positions.is_empty() {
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
    /// 独立打包本批次已捕获的槽。
    pub fn pack(&self) -> (Vec<[[f32; 3]; 4]>, Vec<u32>) {
        self.pack_over(None)
    }

    /// 按相同顺序拼接局部三角形与四边形属性，供单个 BLAS 使用。
    /// 第 i 条属性对应本 BLAS 中编号 2i、2i+1 的三角形，顺序跨 section 拼接后仍成立。
    /// 属性按 u32 排列为数量、每面 RGB8 与第 24 位裁切标志、每面八个 UV 浮点字。
    pub fn pack_over(&self, previous: Option<&Self>) -> (Vec<[[f32; 3]; 4]>, Vec<u32>) {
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
        let count: usize = meshes.clone().map(|mesh| mesh.positions.len()).sum();
        let mut vertices = Vec::with_capacity(count);
        let mut attributes = Vec::with_capacity(1 + count * 9);
        attributes.push(count as u32);
        for mesh in meshes.clone() {
            vertices.extend_from_slice(&mesh.positions);
            attributes.extend_from_slice(&mesh.colors);
        }
        for mesh in meshes {
            attributes.extend_from_slice(bytemuck::cast_slice(&mesh.uv));
        }
        (vertices, attributes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partial_refresh_preserves_other_meshes_and_published_version() {
        let mut batch = VirtualSection::default();
        for slot in [0, 63] {
            let mut mesh = Mesh::default();
            let points =
                std::array::from_fn(|i| [slot as f32, i as f32, 0., i as f32, slot as f32]);
            mesh.quad(&points, [0.; 3], 0xff0000, 1);
            batch.replace(slot, mesh);
        }
        let mut next = VirtualSection::default();
        crate::Terrain::default()
            .apply(bytemuck::cast_slice(&[0u32, 0, 0, 0, 0, 0]), &mut next, 1)
            .unwrap();
        assert_eq!(batch.pack().0.len(), 2);
        let (positions, words) = next.pack_over(Some(&batch));
        next.inherit_unchanged(&mut batch);
        assert_eq!(next.pack(), (positions.clone(), words.clone()));
        assert_eq!(batch.pack().0.len(), 1);
        assert_eq!(positions.len(), 1);
        assert_eq!(positions[0].map(|v| v[1]), [0., 1., 2., 3.]);
        assert_eq!(&words[..2], &[1, 0x01ff0000]);
        let uv: &[f32] = bytemuck::cast_slice(&words[2..]);
        assert_eq!(uv, &[0., 63., 1., 63., 2., 63., 3., 63.]);
    }
}
