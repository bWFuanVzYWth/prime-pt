//! 一个世界网格对齐的 4×4×4 section BLAS 发布单位。
use super::{Mesh, rectangle::BAND_COUNT};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Default, PartialEq, Serialize, Deserialize)]
pub(super) enum Section {
    #[default]
    Unavailable,
    Empty,
    Geometry(Box<Mesh>),
}

/// 顶点、材质属性、微图索引与逐面发光强度。
pub type PackedGeometry = (Vec<[[f32; 3]; 4]>, Vec<u32>, Vec<u32>, Vec<f32>);

struct Band {
    #[cfg(feature = "upload-bench")]
    timings: [u64; 3],
    mesh: Mesh,
    rules: Vec<u32>,
}

/// 一个资源代内、一个世界坐标的矩形派生数据。候选版本只拥有重算的层段，
/// 其余层段借用已发布版本；成功发布时一次移交，撤销候选无需改写旧版本。
#[derive(Default)]
pub struct RectangleCache {
    bands: [Option<Box<Band>>; BAND_COUNT],
    inherited: u32,
}

impl RectangleCache {
    /// 在区块管理器确认替换后移入借用的层段；空层段也按同一掩码发布。
    pub fn inherit(&mut self, old: &mut Self) {
        for (i, band) in self.bands.iter_mut().enumerate() {
            if self.inherited & (1 << i) != 0 {
                *band = old.bands[i].take();
            }
        }
        self.inherited = 0;
    }
}

impl Section {
    pub(super) fn from_mesh(mut mesh: Mesh) -> Self {
        if mesh.positions.is_empty() && mesh.cells.is_empty() {
            Self::Empty
        } else {
            mesh.index_cells();
            Self::Geometry(Box::new(mesh))
        }
    }
    fn mesh(&self) -> Option<&Mesh> {
        match self {
            Self::Geometry(m) => Some(m),
            _ => None,
        }
    }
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
    /// 将本轮确认相同的槽退回借用状态，返回仍需参与发布的槽是否非空。
    pub fn retain_changes(&mut self, previous: &Self) -> bool {
        let mut changed = false;
        for (next, old) in self.sections.iter_mut().zip(&previous.sections) {
            if *next == *old {
                *next = Section::Unavailable;
            }
            changed |= !matches!(next, Section::Unavailable);
        }
        changed
    }

    #[cfg(test)]
    pub(super) fn replace(&mut self, slot: usize, mesh: Mesh) {
        self.sections[slot] = Section::from_mesh(mesh);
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
    ) -> PackedGeometry {
        self.pack(previous, None, catalog, packer).0
    }

    /// 刷新同坐标、同模型目录的网格。旧派生数据必须与 previous 配对且已完成发布。
    /// 返回的候选缓存由调用者随几何一起发布或丢弃。
    pub fn pack_update(
        &self,
        previous: Option<(&Self, &RectangleCache)>,
        catalog: &super::Terrain,
        packer: &mut super::RectanglePacker,
    ) -> (PackedGeometry, RectangleCache) {
        self.pack(
            previous.map(|p| p.0),
            previous.map(|p| p.1),
            catalog,
            packer,
        )
    }

    fn pack(
        &self,
        previous: Option<&Self>,
        cache: Option<&RectangleCache>,
        catalog: &super::Terrain,
        packer: &mut super::RectanglePacker,
    ) -> (PackedGeometry, RectangleCache) {
        #[cfg(feature = "upload-bench")]
        let merge_start = std::time::Instant::now();
        let meshes = self
            .sections
            .iter()
            .enumerate()
            .filter_map(|(i, next)| match next {
                Section::Unavailable => previous?.sections[i].mesh(),
                _ => next.mesh(),
            });
        let world = meshes.clone().next().map_or([0; 3], |m| m.world);
        let mut next = RectangleCache::default();
        if let (Some(old), Some(_)) = (previous, cache) {
            for i in 0..BAND_COUNT {
                let same = self.sections.iter().zip(&old.sections).all(|(new, old)| {
                    if matches!(new, Section::Unavailable) {
                        return true;
                    }
                    match (new.mesh(), old.mesh()) {
                        (Some(a), Some(b)) => a.same_band(b, i),
                        (Some(m), None) | (None, Some(m)) => m.band_cells(i).is_empty(),
                        (None, None) => true,
                    }
                });
                if same {
                    next.inherited |= 1 << i;
                }
            }
        }
        let inherited = next.inherited;
        let build = |scratch: &mut Option<super::rectangle::BandScratch>,
                     (i, result): (usize, &mut Option<Box<Band>>)| {
            if inherited & (1 << i) != 0 {
                return;
            }
            let inputs = meshes
                .clone()
                .map(|m| (m, m.band_cells(i)))
                .filter(|(_, c)| !c.is_empty());
            if inputs.clone().next().is_none() {
                return;
            }
            let mut mesh = Mesh::default();
            let scratch = scratch.get_or_insert_with(Default::default);
            let rules = scratch.merge(inputs, &catalog.rules, world, &mut mesh);
            *result = Some(Box::new(Band {
                mesh,
                rules,
                #[cfg(feature = "upload-bench")]
                timings: scratch.timings,
            }));
        };
        if let Some(pool) = catalog.worker_pool() {
            pool.install(|| {
                next.bands
                    .par_iter_mut()
                    .enumerate()
                    .for_each_init(|| None, build)
            });
        } else {
            next.bands
                .iter_mut()
                .enumerate()
                .for_each(|band| build(&mut packer.scratch, band));
        }
        #[cfg(feature = "upload-bench")]
        {
            packer.merge_time = merge_start.elapsed();
            packer.band_times = next.bands.iter().flatten().map(|b| b.timings).collect();
        }
        let bands = next.bands.iter().enumerate().filter_map(|(i, b)| {
            if inherited & (1 << i) != 0 {
                cache?.bands[i].as_deref()
            } else {
                b.as_deref()
            }
        });
        let raw = meshes.clone().map(|m| m.positions.len()).sum();
        let mut geometry = Self::assemble(meshes, bands, catalog.worker_pool());
        if catalog.use_pbr {
            separate_sheets(&mut geometry, raw);
        }
        (geometry, next)
    }

    fn assemble<'a>(
        raw: impl Iterator<Item = &'a Mesh> + Clone + Send + Sync,
        bands: impl Iterator<Item = &'a Band> + Clone + Send + Sync,
        pool: Option<&rayon::ThreadPool>,
    ) -> PackedGeometry {
        let meshes = raw.clone().chain(bands.clone().map(|b| &b.mesh));
        let count: usize = meshes.clone().map(|mesh| mesh.positions.len()).sum();
        // 两列输出只读同一批网格，可以独立填充；小网格就地完成。
        let vertex_columns = || {
            let mut vertices = Vec::with_capacity(count);
            let emits = meshes
                .clone()
                .any(|mesh| mesh.emission.iter().any(|&level| level != 0));
            let mut emission = Vec::with_capacity(if emits { count } else { 0 });
            let has_maps = meshes.clone().any(|mesh| !mesh.opacity.is_empty());
            let mut indices = Vec::with_capacity(if has_maps { count * 2 } else { 0 });
            for mesh in meshes.clone() {
                vertices.extend_from_slice(&mesh.positions);
                if emits {
                    emission.extend(
                        mesh.emission
                            .iter()
                            .map(|&level| super::Terrain::emission_strength(level)),
                    );
                }
                if has_maps {
                    let base = indices.len();
                    for flags in &mesh.colors {
                        indices.extend([super::opacity::plain_index(flags >> 24); 2]);
                    }
                    for &(quad, pair) in &mesh.opacity {
                        indices[base + quad * 2..base + quad * 2 + 2].copy_from_slice(&pair);
                    }
                }
            }
            (vertices, indices, emission)
        };
        let attribute_column = || {
            let extra: usize = bands.clone().map(|b| b.rules.len()).sum();
            let mut attributes = Vec::with_capacity(1 + count * 9 + extra);
            attributes.push(count as u32);
            for mesh in meshes.clone() {
                attributes.extend_from_slice(&mesh.colors);
            }
            for mesh in raw.clone() {
                attributes.extend_from_slice(bytemuck::cast_slice(&mesh.uv));
            }
            let mut offset = 0;
            for band in bands.clone() {
                for uv in &band.mesh.uv {
                    let mut record: [u32; 8] = bytemuck::cast(*uv);
                    record[0] += offset;
                    attributes.extend(record);
                }
                offset += band.rules.len() as u32;
            }
            for band in bands.clone() {
                attributes.extend_from_slice(&band.rules);
            }
            attributes
        };
        let ((vertices, indices, emission), attributes) =
            if let Some(pool) = pool.filter(|_| count >= 4096) {
                pool.install(|| rayon::join(vertex_columns, attribute_column))
            } else {
                (vertex_columns(), attribute_column())
            };
        (vertices, attributes, indices, emission)
    }
}

// Part::new 只能看见同一个烘焙部件。这里还可以发现不同部件、不同方块之间的
// 反向贴片。只处理唯一、完全重合的平面裸片，保留两套 UV、乘色与原始三角形。
fn separate_sheets((positions, words, indices, _): &mut PackedGeometry, raw: usize) {
    const SINGLE: u32 = 1 << 25;
    const TRANSLUCENT: u32 = 1 << 28;
    let mut candidates = Vec::new();
    for (i, q) in positions[..raw].iter().enumerate() {
        if words[1 + i] & (SINGLE | TRANSLUCENT) != 0 {
            continue;
        }
        let mut key = q.map(|p| p.map(|x| if x == 0. { 0 } else { x.to_bits() }));
        key.sort_unstable();
        candidates.push((key, i));
    }
    candidates.sort_unstable();
    for pair in candidates.chunk_by(|a, b| a.0 == b.0) {
        let [(_, i), (_, j)] = pair else { continue };
        let (a, b) = (positions[*i], positions[*j]);
        if !(0..4).any(|k| (0..4).all(|n| a[n] == b[(k + 4 - n) % 4]))
            || !super::thin::material_thin(std::iter::once(a))
        {
            continue;
        }
        for i in [*i, *j] {
            let flags = &mut words[1 + i];
            // 光源表也读取该位，直采和实际命中都只能使用朝向来光的那张面。
            *flags |= SINGLE;
            if let Some(map) = indices.get_mut(2 * i..2 * i + 2) {
                // 双面 OMM 的已覆盖区域会绕过 any-hit；仅这对面退回软件覆盖和裁背。
                if map.iter().any(|&m| m != mc_opacity::OPAQUE) {
                    *flags |= 1 << 24;
                }
                map.fill(mc_opacity::UNKNOWN);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paired_sheets_keep_uv_and_require_backface_test() {
        let front = [[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.]];
        let mut back = front;
        back.reverse();
        let mut g = (
            vec![front, back],
            vec![2, 0, 0, 11, 12],
            vec![mc_opacity::OPAQUE, mc_opacity::OPAQUE, 7, 7],
            vec![],
        );
        separate_sheets(&mut g, 2);
        assert_eq!(g.1, [2, 2 << 24, 3 << 24, 11, 12]);
        assert_eq!(g.2, [mc_opacity::UNKNOWN; 4]);
        for other in [front, back.map(|[x, y, _]| [x, y, 0.00001])] {
            let mut g = (vec![front, other], vec![2, 0, 0], vec![], vec![]);
            separate_sheets(&mut g, 2);
            assert_eq!(g.1, [2, 0, 0]);
        }
    }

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
        assert!(!capture.retain_changes(&published));
        capture.replace(63, mesh(packed ^ 1, 7));
        assert!(capture.retain_changes(&published));
        capture.replace(63, mesh(packed, 6));
        assert!(capture.retain_changes(&published));
        capture.replace(63, Mesh::default());
        assert!(capture.retain_changes(&published));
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
