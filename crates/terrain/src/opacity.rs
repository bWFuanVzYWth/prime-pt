//! 资源换代时将烘焙模型的 UV 对应到 OMM 目录。流式构建只复制固定索引。
use super::Terrain;
use mc_opacity::{Catalog, Coverage};

pub(super) fn plain_index(flags: u32) -> u32 {
    if flags & (1 | 2 | 16) == 0 {
        mc_opacity::OPAQUE
    } else {
        mc_opacity::UNKNOWN
    }
}

pub(super) fn surface_coverage(flags: u32, coverage: Option<Coverage>) -> (u32, [u32; 2]) {
    if flags & 1 != 0
        && flags & 16 == 0
        && let Some(map) = coverage
    {
        // 精确单面模板的已覆盖微三角仍调用 any-hit 做裁背。
        return (if map.exact { flags & !1 } else { flags }, map.indices);
    }
    (flags, [plain_index(flags); 2])
}

impl Terrain {
    /// 在资源目录完整、首个 section 尚未建网时烘焙。生成的索引只对同代 map 表有效。
    pub fn prepare_opacity(
        &mut self,
        catalog: &mut Catalog,
        limits: [u32; 2],
    ) -> super::Result<()> {
        let mut forced = vec![false; self.parts.len()];
        let mut ids = Vec::new();
        for block in self.states.values().filter(|b| b.force_cutout) {
            ids.clear();
            block.model.all_parts(&mut ids);
            for &id in &ids {
                *forced
                    .get_mut(id as usize)
                    .ok_or("unknown cutout model part")? = true;
            }
        }
        for (part, forced) in self.parts.iter_mut().zip(forced) {
            if !forced && !part.quads.iter().any(|q| q.flags & 1 != 0) {
                continue;
            }
            part.raw_opacity = part
                .quads
                .iter()
                .map(|q| {
                    if q.flags & 16 != 0 || !forced && q.flags & 1 == 0 {
                        return Coverage::default();
                    }
                    if let Some(face) = q.tile {
                        self.rules.prepare_tile(q.rule, face, catalog, limits);
                    }
                    catalog.prepare(q.points.map(|p| [p[3], p[4]]), 1, false, limits)
                })
                .collect();
            // 下落实例按部件建 BLAS，混在同一部件内的单面几何由 any-hit 裁背。
            if part.untinted && part.quads.iter().any(|q| q.flags & 3 == 3) {
                part.falling_opacity = part.raw_opacity.clone();
                for (q, coverage) in part.quads.iter().zip(&mut part.falling_opacity) {
                    if q.flags & 3 == 3 {
                        *coverage =
                            catalog.prepare(q.points.map(|p| [p[3], p[4]]), 1, true, limits);
                    }
                }
            }
        }
        self.rules.set_alpha_bounds(catalog);
        self.opacity_enabled = true;
        Ok(())
    }

    /// 当前资源代已经安装 OMM，静态地形和下落方块须在构建 BLAS 时绑定相应目录。
    pub fn uses_opacity(&self) -> bool {
        self.opacity_enabled
    }
}
