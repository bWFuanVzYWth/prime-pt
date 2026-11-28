//! 4×4×4 section 的捕获计划，每次开启会话都从整批脏状态开始。
use super::{Mesh, Result};

/// 一个对齐的 BLAS 发布单位，独立替换来自 Minecraft 的子 section。
pub struct VirtualSection {
    sections: [Mesh; 64],
    origin: [i32; 3],
    settings: i32,
    dirty: u64,
}
impl Default for VirtualSection {
    fn default() -> Self {
        Self {
            sections: std::array::from_fn(|_| Mesh::default()),
            origin: [0; 3],
            settings: -1,
            dirty: u64::MAX,
        }
    }
}
impl VirtualSection {
    /// 转发单个 section 或整列的变化，列边界也影响邻居。
    pub fn invalidate(&mut self, x: i32, y: i32, z: i32, column: bool) {
        let [ox, oy, oz] = self.origin;
        if column {
            for dz in 0..4 {
                for dx in 0..4 {
                    if (ox + dx).abs_diff(x) <= 1 && (oz + dz).abs_diff(z) <= 1 {
                        self.dirty |= 0x0001_0001_0001_0001u64 << (4 * dz + dx);
                    }
                }
            }
        } else if let [dx @ 0..=3, dy @ 0..=3, dz @ 0..=3] = [x - ox, y - oy, z - oz] {
            self.dirty |= 1u64 << (16 * dy + 4 * dz + dx);
        }
    }

    /// 更新对齐原点并取走本次捕获掩码。
    pub fn take(&mut self, position: [i32; 3], settings: i32, reload: bool) -> u64 {
        let next = position.map(|c| c.div_euclid(64) * 4);
        if next != self.origin {
            self.sections = std::array::from_fn(|_| Mesh::default());
        }
        if reload || next != self.origin || self.settings != settings {
            self.dirty = u64::MAX;
            self.origin = next;
            self.settings = settings;
        }
        std::mem::take(&mut self.dirty)
    }
    /// 返回当前批次起始 section 的坐标。
    pub fn origin(&self) -> [i32; 3] {
        self.origin
    }
    pub(crate) fn replace(&mut self, slot: usize, mesh: Mesh) {
        self.sections[slot] = mesh;
    }
    /// 合并当前批次的三角形与着色属性，供渲染器发布。
    pub(crate) fn pack(&self, size: [u32; 2]) -> Result<(Vec<[[f32; 4]; 3]>, Vec<u8>)> {
        let bytes: usize = self.sections.iter().map(|s| s.attributes.len()).sum();
        let materials = u32::try_from(24 + bytes).map_err(|_| "region exceeds shader offsets")?;
        let texels = materials
            .checked_add(224)
            .ok_or("material offset overflow")?;
        let mut triangles = Vec::with_capacity(bytes / 24);
        let mut data = Vec::new();
        data.extend(bytemuck::bytes_of(&[
            24, materials, texels, size[0], size[1], 0,
        ]));
        for s in &self.sections {
            triangles.extend_from_slice(&s.triangles);
            data.extend_from_slice(&s.attributes);
        }
        for flags in [0u32, 8] {
            let mut words = [0u32; 28];
            words[18] = flags;
            words[22] = 1f32.to_bits();
            words[23] = 1f32.to_bits();
            data.extend(bytemuck::bytes_of(&words));
        }
        Ok((triangles, data))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::Terrain;

    fn mesh(marker: f32) -> Mesh {
        let mut mesh = Mesh::default();
        mesh.quad(&[[marker; 5]; 4], [0.; 3], 0xffffff, 0);
        mesh
    }

    #[test]
    fn section_removal_reuses_neighbors_in_the_same_blas() {
        let mut terrain = Terrain::default();
        let position = [-1, 0, 0];
        assert_eq!(terrain.batch.take(position, 0, false), u64::MAX);
        assert_eq!(terrain.batch.origin(), [-4, 0, 0]);
        terrain.batch.replace(1, mesh(1.));
        terrain.batch.replace(3, mesh(3.));
        // 同一子 section 多次变脏，Java 只收到一位。越过批次外的通知被忽略。
        for x in [-5, -3, -3] {
            terrain.batch.invalidate(x, 0, 0, false);
        }
        assert_eq!(terrain.batch.take(position, 0, false), 1 << 1);
        let packet = [0u32, 0, 0, 0, 1, 0];
        terrain.apply(bytemuck::cast_slice(&packet)).unwrap();
        let (triangles, _) = terrain.pack().unwrap();
        assert_eq!(triangles.len(), 2);
        assert_eq!(triangles[0][0][0], 3.);
        assert_eq!(terrain.batch.take(position, 0, false), 0);
        assert_eq!(terrain.batch.take([0, 0, 0], 0, false), u64::MAX);
        assert!(terrain.pack().unwrap().0.is_empty());
    }
}
