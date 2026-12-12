//! 消费一次性捕获的 section 与邻域状态。原版模型部件、状态对遮挡规则和图集按资源世代共享。
mod biome;
mod face_rules;
mod raw;
mod section_file;
pub use section_file::{SectionExporter, section_path};
mod export;
pub use export::ExportResources;
mod fluid;
mod rectangle;
pub use rectangle::RectanglePacker;
mod model;
mod opacity;
mod virtual_section;
pub use virtual_section::{PackedGeometry, RectangleCache, VirtualSection};
mod state;
mod thin;
mod tint;
use std::collections::HashMap;
type Result<T> = std::result::Result<T, &'static str>;

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (head, tail) = self
            .0
            .split_at_checked(n)
            .ok_or("truncated section packet")?;
        self.0 = tail;
        Ok(head)
    }
    fn word(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn double(&mut self) -> Result<f64> {
        Ok(f64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn float(&mut self) -> Result<f32> {
        Ok(f32::from_bits(self.word()?))
    }
    fn points(&mut self) -> Result<[[f32; 5]; 4]> {
        let mut p = [[0.; 5]; 4];
        for row in &mut p {
            for v in row {
                *v = self.float()?;
            }
        }
        Ok(p)
    }
    fn sub(&mut self) -> Result<Reader<'a>> {
        let n = self.word()?;
        Ok(Reader(self.take(n as usize)?))
    }
}
/// 一个可在线程间只读共享的完整 section 输入，所有切片均借自本次同步 FFM 包。
struct Snapshot<'a> {
    cutout_leaves: bool,
    absolute: [i32; 3],
    grid: &'a [u8],
    biomes: tint::BiomeLayers<'a>,
}
impl<'a> Snapshot<'a> {
    fn read(r: &mut Reader<'a>) -> Result<Self> {
        Ok(Self {
            cutout_leaves: r.word()? != 0,
            absolute: [r.word()? as i32, r.word()? as i32, r.word()? as i32],
            grid: r.take(18 * 18 * 18 * 4)?,
            biomes: tint::BiomeLayers::read(r)?,
        })
    }
}
struct ModelQuad {
    emission: u8,
    sprite: [u32; 2],
    tile: Option<rectangle::Face>,
    rule: u32,
    face: u32,
    tint: u32,
    flags: u32,
    points: [[f32; 5]; 4],
}
impl ModelQuad {
    // 玻璃板顶/底的 cullface 常为 6（不剔除），不能用它判断实际接触面。
    // 只接受位于格子边界、法线向外的面，内缩面和倾斜模型保持原样。
    fn pane_boundary(&self) -> Option<(usize, usize)> {
        if self.flags & 16 == 0 {
            return None;
        }
        let face = ((self.flags >> 5).checked_sub(1)?) as usize;
        let axis = [1, 1, 2, 2, 0, 0][face];
        if self.face != 6 && self.face != face as u32
            || !self.points.iter().all(|p| p[axis] == (face & 1) as f32)
        {
            return None;
        }
        // 资源包可以覆写着色方向。几何朝向以两个三角形的真实绕序为准。
        let [a, b, c, d] = self.points;
        let u = (axis + 1) % 3;
        let v = (axis + 2) % 3;
        let sign = if face & 1 != 0 { 1. } else { -1. };
        [(b, c), (c, d)]
            .iter()
            .all(|(p, q)| {
                sign * ((p[u] - a[u]) * (q[v] - a[v]) - (p[v] - a[v]) * (q[u] - a[u])) > 0.
            })
            .then_some((face, axis))
    }

    fn opposite_patch(&self, other: &Self, face: usize, axis: usize) -> bool {
        if other.pane_boundary() != Some((face ^ 1, axis)) {
            return false;
        }
        let u = (axis + 1) % 3;
        let v = (axis + 2) % 3;
        (0..4).any(|k| {
            (0..4).all(|i| {
                let a = self.points[i];
                let b = other.points[(k + 4 - i) % 4];
                a[u] == b[u] && a[v] == b[v]
            })
        })
    }

    fn is_overlay(&self, block: &state::Block) -> bool {
        block.wire && self.tint == u32::MAX
            || block.grass_overlay
                && self.tint != u32::MAX
                && self.points.iter().any(|p| p[1] != self.points[0][1])
    }
}
/// 与 BLAS 图元顺序一致的三列。每个 quad 的四个 xyz 共 48 B，属性保留原始 UV 与 RGB8。
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Mesh {
    emission: Vec<u8>,
    fluid_uv: Vec<[u32; 9]>,
    cells: Vec<rectangle::Cell>,
    world: [i32; 3],
    positions: Vec<[[f32; 3]; 4]>,
    uv: Vec<[[f32; 2]; 4]>,
    colors: Vec<u32>,
    // 仅保存需要纹素覆盖测试的面的硬件索引。
    opacity: Vec<(usize, [u32; 2])>,
}
impl PartialEq for Mesh {
    fn eq(&self, other: &Self) -> bool {
        let Self {
            emission,
            fluid_uv,
            cells,
            world,
            positions,
            uv,
            colors,
            opacity,
        } = self;
        world == &other.world && colors == &other.colors && emission == &other.emission
            && cells == &other.cells && fluid_uv == &other.fluid_uv && opacity == &other.opacity
            && bytemuck::cast_slice::<_, u32>(positions) == bytemuck::cast_slice::<_, u32>(&other.positions)
            // UV 列也承载按位编码的规则，必须保留 NaN 载荷和符号位。
            && bytemuck::cast_slice::<_, u32>(uv) == bytemuck::cast_slice::<_, u32>(&other.uv)
    }
}
impl Mesh {
    fn quad(
        &mut self,
        points: &[[f32; 5]; 4],
        offset: [f32; 3],
        rgb: u32,
        flags: u32,
        emission: u8,
    ) {
        self.emission.push(emission);
        self.positions
            .push(points.map(|v| std::array::from_fn(|i| v[i] + offset[i])));
        self.uv.push(points.map(|v| [v[3], v[4]]));
        self.colors.push((rgb & 0xffffff) | (flags << 24));
    }
}

/// 资源表保存完整部件的可见面集合。模板只使用资源代内固定的 UV、裁切和乘色。
struct Part {
    raw_opacity: Vec<mc_opacity::Coverage>,
    quads: Vec<ModelQuad>,
    faces: u32,
    untinted: bool,
}
impl Part {
    fn new(mut quads: Vec<ModelQuad>) -> Self {
        // 反向重合的十字草片常把背面 UV 镜像，须分别裁背。只有覆盖、材质和插值
        // 都相同的一对裸片才可共享双面三角形，使静态纹理使用二态 OMM。
        let mut shared = Vec::new();
        for i in 0..quads.len() {
            let (before, rest) = quads.split_at_mut(i);
            let q = &mut rest[0];
            for (j, other) in before.iter_mut().enumerate() {
                if other.face != q.face {
                    continue;
                }
                let Some(k) = (0..4).find(|&k| {
                    (0..4).all(|n| other.points[(k + 4 - n) % 4][..3] == q.points[n][..3])
                }) else {
                    continue;
                };
                other.flags |= 2;
                q.flags |= 2;
                let identical = other.flags == q.flags
                    && other.emission == q.emission
                    && q.flags & 1 != 0
                    && q.tile.is_none()
                    && other.tile.is_none()
                    && other.tint == q.tint
                    && other.sprite == q.sprite
                    && (0..4).all(|n| other.points[(k + 4 - n) % 4] == q.points[n]);
                // 奇数旋转改变对角线；位置和 UV 必须同时构成平行四边形。
                if identical
                    && (k % 2 == 0
                        || (0..5).all(|a| {
                            let p = q.points.map(|v| f64::from(v[a]));
                            p[0] + p[2] == p[1] + p[3]
                        }))
                {
                    shared.push((j, i));
                }
            }
        }
        if !shared.is_empty() {
            let mut omit = vec![false; quads.len()];
            for (front, back) in shared {
                let points = &quads[front].points;
                let copies = quads
                    .iter()
                    .filter(|q| {
                        q.face == quads[front].face
                            && q.points
                                .iter()
                                .all(|p| points.iter().any(|v| p[..3] == v[..3]))
                    })
                    .take(3)
                    .count();
                if copies == 2 {
                    quads[front].flags &= !2;
                    omit[back] = true;
                }
            }
            let mut omit = omit.into_iter();
            quads.retain(|_| !omit.next().unwrap());
        }
        let faces = quads.iter().fold(0, |mask, q| mask | 1 << q.face);
        let untinted = quads.iter().all(|q| q.tint == u32::MAX);
        Self {
            raw_opacity: Vec::new(),
            quads,
            faces,
            untinted,
        }
    }
}

/// 工作线程处理资源代拥有的 section。跨帧作业移动目录所有权。
/// 会话退出时显式 join，保证 FFM 卸载 DLL 前所有线程都已离开模块。
struct MeshWorkers {
    pool: Option<rayon::ThreadPool>,
    threads: Vec<std::thread::JoinHandle<()>>,
}
impl MeshWorkers {
    fn new() -> Result<Self> {
        let mut workers = Self {
            pool: None,
            threads: Vec::new(),
        };
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(std::thread::available_parallelism().map_or(1, usize::from))
            .spawn_handler(|worker| {
                workers.threads.push(
                    std::thread::Builder::new()
                        .name("terrain-mesh".into())
                        .spawn(move || worker.run())?,
                );
                Ok(())
            })
            .build()
            .map_err(|_| "cannot start terrain mesh workers")?;
        workers.pool = Some(pool);
        Ok(workers)
    }
}
impl Drop for MeshWorkers {
    fn drop(&mut self) {
        drop(self.pool.take());
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}
#[derive(Default)]
pub struct Terrain {
    raw_catalog: Option<raw::Catalog>,
    rules: rectangle::Rules,
    opacity_enabled: bool,
    use_pbr: bool,
    workers: Option<MeshWorkers>,
    states: state::States,
    parts: Vec<Part>,
    faces: HashMap<(u32, u32), u32>,
}
impl Terrain {
    /// 实时 PT 用保留的方向编号 7 标明允许薄层散射的完整模型。
    pub fn enable_pbr(&mut self) {
        self.use_pbr = true;
    }
    /// 返回该方块状态自身的光源等级，供下落实例按状态重用烘焙模板。
    pub fn light_level(&self, id: u32) -> Result<u8> {
        self.states
            .get(id)
            .map(|state| state.emission)
            .ok_or("unknown light state")
    }
    /// 资源代内可能由发光方块状态选择的部件，按模板编号直接索引。
    pub fn emitting_parts(&self) -> Vec<bool> {
        let mut emits = vec![false; self.parts.len()];
        let mut parts = Vec::new();
        for state in self.states.values().filter(|s| s.emission != 0) {
            state.model.all_parts(&mut parts);
            for id in parts.drain(..) {
                emits[id as usize] = true;
            }
        }
        emits
    }
    /// 原版光源等级对应旧 Prime 的线性辐射亮度幅度。
    pub fn emission_strength(level: u8) -> f32 {
        (f32::from(level) / 15.0).powi(2)
    }
    /// 以资源代内固定的递增编号枚举所有可独立放置的非空无染色部件。
    pub fn untinted_part_ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.parts
            .iter()
            .enumerate()
            .filter(|(_, p)| p.untinted && !p.quads.is_empty())
            .map(|(i, _)| i as u32)
    }
    /// 借用烘焙部件的局部顶点、材质标志和着色方向，借用期内目录保持有效。
    pub fn untinted_quads(
        &self,
        id: u32,
        atlas: Option<&voxel_material::Atlas>,
    ) -> Result<impl ExactSizeIterator<Item = (&[[f32; 5]; 4], u32, [u32; 2], u8)> + Clone> {
        let part = self
            .parts
            .get(id as usize)
            .filter(|p| p.untinted)
            .ok_or("invalid untinted part")?;
        Ok(part.quads.iter().enumerate().map(move |(i, q)| {
            if self.use_pbr {
                let mask = atlas.map_or(0, |atlas| {
                    atlas.quad_features(q.points.map(|p| [p[3], p[4]]))
                });
                let dielectric = mask & voxel_material::features::DIELECTRIC != 0;
                if q.flags & 16 != 0
                    || dielectric && mask & voxel_material::features::NON_DIELECTRIC == 0
                {
                    return (
                        &q.points,
                        (q.flags & !3) | 16,
                        [mc_opacity::OPAQUE; 2],
                        q.emission,
                    );
                }
                if dielectric {
                    return (&q.points, q.flags, [mc_opacity::UNKNOWN; 2], q.emission);
                }
            }
            let (flags, indices) =
                opacity::surface_coverage(q.flags, part.raw_opacity.get(i).copied());
            (&q.points, flags, indices, q.emission)
        }))
    }
    /// 对应 FallingBlockRenderer 的 randomSeedPos。只返回当前可共享的完整模型部件。
    pub fn parts_at(&self, id: u32, pos: [i32; 3], out: &mut Vec<u32>) -> Result<()> {
        let block = self.states.get(id).ok_or("unknown block state")?;
        let seed = model::position_seed(std::array::from_fn(|i| {
            pos[i].wrapping_add(block.seed_delta[i])
        }));
        out.clear();
        block
            .model
            .collect(&mut model::LegacyRandom::new(seed), out);
        out.retain(|&id| {
            self.parts
                .get(id as usize)
                .is_some_and(|p| p.untinted && !p.quads.is_empty())
        });
        Ok(())
    }
    /// 解码资源增量并重建快照涉及的 section。
    pub fn apply(&mut self, packet: &[u8], batch: &mut VirtualSection, mask: u64) -> Result<()> {
        let slots = self.install_catalog_delta(packet)?;
        if mask.count_ones() > 1 {
            self.prepare_workers()?;
        }
        self.build_captured(slots, batch, mask)
    }
    /// 定位捕获包的资源增量和槽数据。只读取长度字段，宿主可分别移交给工作帧。
    pub fn split_capture(packet: &[u8]) -> Result<(&[u8], &[u8])> {
        if let Some(slots) = packet.strip_prefix(&[0; 16]) {
            return Ok((&[], slots));
        }
        let mut r = Reader(packet);
        if r.word()? != 0 {
            r.word()?;
        }
        for _ in 0..3 {
            r.sub()?;
        }
        Ok(packet.split_at(packet.len() - r.0.len()))
    }
    /// 已捕获的合法槽只能引用已登记的状态对。新增状态对不改变旧任务的输入；
    /// 覆盖旧遮挡掩码或更换模型则须先排空依赖旧目录的任务。
    pub fn changes_captured_rules(&self, packet: &[u8]) -> Result<bool> {
        if packet.starts_with(&[0; 16]) {
            return Ok(false);
        }
        let mut r = Reader(packet);
        if r.word()? != 0 || !r.sub()?.0.is_empty() || !r.sub()?.0.is_empty() {
            return Ok(true);
        }
        let mut pairs = r.sub()?;
        while !pairs.0.is_empty() {
            let key = (pairs.word()?, pairs.word()?);
            let mask = pairs.word()?;
            if self.faces.get(&key).is_some_and(|v| *v != mask) {
                return Ok(true);
            }
        }
        Ok(false)
    }
    /// 顺序安装本次捕获的目录增量。返回的槽数据只借用输入包。
    pub fn install_catalog_delta<'a>(&mut self, packet: &'a [u8]) -> Result<&'a [u8]> {
        let mut r = Reader(packet);
        let width = r.word()?;
        if width != 0 {
            let height = r.word()?;
            if height == 0 {
                return Err("invalid atlas height");
            }
            self.rules = Default::default();
            self.opacity_enabled = false;
            self.rules.atlas_size = [width, height];
            self.states = Default::default();
            self.parts.clear();
            self.faces.clear();
            self.raw_catalog = None;
        }
        let mut states = r.sub()?;
        let mut changed = Vec::new();
        while !states.0.is_empty() {
            let id = states.word()?;
            changed.push(id);
            self.states.insert(id, state::Block::read(&mut states)?);
        }
        let mut parts = r.sub()?;
        while !parts.0.is_empty() {
            let mut model = Vec::new();
            for _ in 0..parts.word()? {
                let face = parts.word()?;
                let tint = parts.word()?;
                let flags = parts.word()?;
                let emission = u8::try_from(parts.word()?)
                    .ok()
                    .filter(|v| *v <= 15)
                    .ok_or("invalid baked face light level")?;
                if face > 6 || !matches!(flags & 31, 0 | 1 | 16) || flags >> 5 > 6 {
                    return Err("invalid model face");
                }
                let sprite = [parts.word()?, parts.word()?];
                let points = parts.points()?;
                let tile = rectangle::Face::read(&points);
                let rule = tile.map_or(0, |f| self.rules.fixed(f));
                model.push(ModelQuad {
                    emission,
                    sprite,
                    tile,
                    rule,
                    face,
                    tint,
                    flags,
                    points,
                });
            }
            self.parts.push(Part::new(model));
        }
        for id in changed {
            let block = self.states.get_mut(id).unwrap();
            if self.use_pbr && !block.thin {
                let mut ids = Vec::new();
                block.model.all_parts(&mut ids);
                block.thin = thin::material_thin(
                    ids.iter()
                        .filter_map(|i| self.parts.get(*i as usize))
                        .flat_map(|p| p.quads.iter().map(|q| q.points.map(|v| [v[0], v[1], v[2]]))),
                );
            }
            block.rules = self.rules.prepare(&block.model, &self.parts);
            block.glass_pane &= self.use_pbr
                && block.fixed_parts.is_some()
                && block.horizontal == 0.
                && block.vertical == 0.;
            // 只对六个外壁均为完整格子的玻璃建立接触面。资源包的内嵌面和玻璃板
            // 可能只覆盖邻面的一部分，不能直接裁掉整个背面。
            block.glass &= self.use_pbr
                && block.fixed_parts.as_deref().is_some_and(|ids| {
                    let [id] = ids else {
                        return false;
                    };
                    self.parts.get(*id as usize).is_some_and(|p| {
                        p.faces == 63
                            && p.quads.len() == 6
                            && p.quads.iter().all(|q| {
                                q.tile.is_some_and(|t| t.on_boundary(q.face)) && q.flags & 17 != 0
                            })
                    })
                });
            block.face_cells = rectangle::FaceCells::compile(block, &self.parts);
        }
        let mut faces = r.sub()?;
        if width != 0 && faces.0.starts_with(&u32::MAX.to_le_bytes()) {
            faces.word()?;
            self.raw_catalog = Some(raw::Catalog::read(&mut faces, &self.states)?);
            if !faces.0.is_empty() {
                return Err("invalid raw catalog trailer");
            }
        } else {
            self.read_faces(&mut faces)?;
        }
        Ok(r.0)
    }
    fn read_faces(&mut self, faces: &mut Reader<'_>) -> Result<()> {
        while !faces.0.is_empty() {
            self.faces
                .insert((faces.word()?, faces.word()?), faces.word()?);
        }
        Ok(())
    }
    /// 为单个虚拟区块的建网和矩形合并复用会话独占线程池。
    pub fn prepare_workers(&mut self) -> Result<()> {
        if self.workers.is_none() {
            self.workers = Some(MeshWorkers::new()?);
        }
        Ok(())
    }
    /// 借出本代工作池。只读任务在目录交回前收齐，独占的回收任务可延续至池关闭。
    pub fn worker_pool(&self) -> Option<&rayon::ThreadPool> {
        self.workers.as_ref()?.pool.as_ref()
    }

    /// 使用已冻结的目录解码本次请求的全部槽。调用结束后可释放输入。
    pub fn build_captured(
        &self,
        bytes: &[u8],
        batch: &mut VirtualSection,
        mut mask: u64,
    ) -> Result<()> {
        if let Some(raw) = bytes.strip_prefix(&u32::MAX.to_le_bytes()) {
            return self.build_raw(
                raw,
                batch,
                mask,
                #[cfg(feature = "upload-bench")]
                None,
            );
        }
        let mut r = Reader(bytes);
        let mut sections = Vec::new();
        while !r.0.is_empty() {
            let slot = r.word()? as usize;
            if slot >= 64 || mask & (1 << slot) == 0 {
                return Err("invalid section slot");
            }
            let snapshot = match r.word()? {
                0 => None,
                1 => Some(Snapshot::read(&mut r)?),
                _ => return Err("invalid section kind"),
            };
            sections.push((slot, snapshot));
            mask &= !(1 << slot);
        }
        if mask != 0 {
            return Err("missing section slots");
        }
        let parallel = sections.iter().filter(|(_, s)| s.is_some()).take(2).count() == 2;
        let build = |(slot, snapshot): (usize, Option<Snapshot>)| -> Result<_> {
            let mesh = match snapshot {
                Some(snapshot) => self.section::<true>(snapshot, slot, None)?,
                None => Mesh::default(),
            };
            Ok((slot, virtual_section::Section::from_mesh(mesh)))
        };
        let meshes: Vec<_> = if let Some(pool) = self.worker_pool().filter(|_| parallel) {
            use rayon::prelude::*;
            pool.install(|| sections.into_par_iter().map(build).collect::<Result<_>>())?
        } else {
            sections.into_iter().map(build).collect::<Result<_>>()?
        };
        for (slot, section) in meshes {
            batch.sections[slot] = section;
        }
        Ok(())
    }
    fn fluid_neighbors(
        &self,
        center: usize,
        state_id: impl Fn(usize) -> u32,
    ) -> Result<[fluid::State; 27]> {
        // 网格按 Y、Z、X 排列，邻域从中心的左下后方开始。
        let first = center - (18 * 18 + 18 + 1);
        let mut neighbors = [fluid::State::default(); 27];
        for (slot, neighbor) in neighbors.iter_mut().enumerate() {
            let [x, y, z] = [slot % 3, slot / 9, slot / 3 % 3];
            let id = state_id(first + (y * 18 + z) * 18 + x);
            *neighbor = self.states.get(id).ok_or("missing fluid neighbor")?.fluid;
        }
        Ok(neighbors)
    }

    fn section<const USE_TEMPLATES: bool>(
        &self,
        snapshot: Snapshot,
        slot: usize,
        raw_faces: Option<&face_rules::Rules>,
    ) -> Result<Mesh> {
        let Snapshot {
            cutout_leaves,
            absolute,
            grid,
            biomes,
        } = snapshot;
        let state = |i: usize| u32::from_le_bytes(grid[i * 4..i * 4 + 4].try_into().unwrap());
        let origin = [slot & 3, slot >> 4, slot >> 2 & 3].map(|v| (v * 16) as f32);
        let mut mesh = Mesh {
            world: std::array::from_fn(|i| absolute[i] - origin[i] as i32),
            ..Default::default()
        };
        let mut parts = Vec::new();
        let mut pairs = [(u32::MAX, u32::MAX, 0u32); 256];
        for pos in 0..4096 {
            let at = [pos & 15, pos >> 8, pos >> 4 & 15];
            let [x, y, z] = at;
            let cell = ((y + 1) * 18 + z + 1) * 18 + x + 1;
            let id = state(cell);
            let block = self.states.get(id).ok_or("missing block state")?;
            let local = std::array::from_fn(|i| origin[i] + at[i] as f32);
            // 六面均连接同一状态的流体时 FluidRenderer 不会产生任何面。
            if block.fluid.kind != 0
                && [
                    cell - 324,
                    cell + 324,
                    cell - 18,
                    cell + 18,
                    cell - 1,
                    cell + 1,
                ]
                .into_iter()
                .any(|n| state(n) != id)
            {
                let cells = self.fluid_neighbors(cell, &state)?;
                let rgb = if block.fluid.kind == 1 {
                    tint::Tint::WATER.color(0, at, &biomes)?
                } else {
                    0xffffff
                };
                fluid::emit(&cells, local, rgb, block.emission, self.use_pbr, &mut mesh)?;
            }
            if matches!(block.model, model::Model::Empty) {
                continue;
            }
            let neighbors = [
                cell - 324,
                cell + 324,
                cell - 18,
                cell + 18,
                cell - 1,
                cell + 1,
            ];
            let mut mask = 1 << 6;
            let mut contacts = 0;
            for (face, n) in neighbors.into_iter().enumerate() {
                let other = state(n);
                let entry = &mut pairs[(id.wrapping_mul(31).wrapping_add(other) & 255) as usize];
                if (entry.0, entry.1) != (id, other) {
                    *entry = (
                        id,
                        other,
                        if let Some(rules) = raw_faces {
                            rules.mask(id, other, cutout_leaves)?
                        } else {
                            *self.faces.get(&(id, other)).ok_or("missing face rule")?
                        },
                    );
                }
                mask |= entry.2 & (1 << face);
                // 邻域包含 section 外一圈。进入哪一侧，就只用那一侧的介质参数。
                if block.glass
                    && mask & (1 << face) != 0
                    && self.states.get(other).is_some_and(|b| b.glass)
                {
                    contacts |= 1 << face;
                }
            }
            if USE_TEMPLATES && let Some(template) = &block.face_cells {
                template.emit(local, mask, &mut mesh.cells);
                continue;
            }
            let world = std::array::from_fn(|i| absolute[i] + at[i] as i32);
            let selected = if let Some(fixed) = &block.fixed_parts {
                fixed
            } else {
                let seed =
                    model::position_seed(std::array::from_fn(|i| world[i] + block.seed_delta[i]));
                parts.clear();
                block
                    .model
                    .collect(&mut model::LegacyRandom::new(seed), &mut parts);
                &parts
            };
            let shift = model::offset(world, block.horizontal, block.vertical);
            let offset = std::array::from_fn(|i| local[i] + shift[i]);
            // ModelBlockRenderer.forceOpaque 对关闭 cutoutLeaves 的树叶禁用 alpha 裁切。
            let first_cell = mesh.cells.len();
            for &part in selected {
                let model = self.parts.get(part as usize).ok_or("unknown model part")?;
                if model.faces & mask == 0 {
                    continue;
                }
                let rules = block.rules.get(&part);
                for (index, q) in model.quads.iter().enumerate() {
                    if mask & (1 << q.face) == 0 {
                        continue;
                    }
                    let mut contact = contacts & (1 << q.face) != 0;
                    if block.glass_pane
                        && let Some((face, axis)) = q.pane_boundary()
                    {
                        let other = self
                            .states
                            .get(state(neighbors[face]))
                            .ok_or("missing pane neighbor")?;
                        // 实心邻面直接接收光线，避免薄板端盖和墙在完全相同的 t 竞争。
                        if other.fluid.cover[face ^ 1] == 1.
                            && !other.glass
                            && !other.glass_pane
                            && block.emission == 0
                            && q.emission == 0
                        {
                            continue;
                        }
                        if other.glass_pane
                            && let Some(back) = other
                                .fixed_parts
                                .iter()
                                .flatten()
                                .filter_map(|&id| self.parts.get(id as usize))
                                .flat_map(|p| &p.quads)
                                .find(|b| q.opposite_patch(b, face, axis))
                        {
                            // 每个臂单独匹配；上下两层的连接方向可能不同。
                            if back.sprite == q.sprite
                                && q.tint == u32::MAX
                                && back.tint == u32::MAX
                                && other.emission == 0
                                && block.emission == 0
                                && back.emission == 0
                                && q.emission == 0
                            {
                                continue;
                            }
                            contact = true;
                        }
                    }
                    let color = block.tint.color(q.tint, at, &biomes)?;
                    let flags = if contact {
                        // 标为单面透射，避免共面出射面随机胜出而错误地进入空气。
                        (q.flags & !1) | 16 | 2
                    } else if block.leaves && !cutout_leaves {
                        q.flags & !1
                    } else if block.force_cutout {
                        // 红石线的原版半透明层是一张贴花。PT 若同时看见两位，会把
                        // 穿过镂空贴片解释成进入封闭介质，后续玻璃的 IOR 也随之出错。
                        if self.use_pbr {
                            (q.flags & !16) | 1
                        } else {
                            q.flags | 1
                        }
                    } else {
                        q.flags
                    };
                    let flags = if self.use_pbr && block.thin {
                        (flags & 31) | (7 << 5)
                    } else {
                        flags
                    };
                    // 镂空模板绑定本格实际选中的模型旋转。带叠层的模型仍共用原来的组合规则。
                    let map_tile = self.opacity_enabled
                        && flags & 1 != 0
                        && !block.wire
                        && !block.grass_overlay;
                    if let Some(cell) = q
                        .tile
                        .filter(|_| !map_tile || self.rules.has_flat_tile(q.rule))
                        .and_then(|f| {
                            f.cell(
                                offset,
                                if map_tile {
                                    q.rule
                                } else {
                                    rules.map_or(q.rule, |r| r[index])
                                },
                                q.sprite,
                                color & 0xffffff
                                    | flags << 24
                                    | if q.is_overlay(block) {
                                        rectangle::OVERLAY
                                    } else {
                                        0
                                    },
                                block.seed_delta,
                            )
                        })
                    {
                        mesh.cells
                            .push(cell.with_emission(block.emission.max(q.emission)));
                    } else {
                        let (flags, indices) =
                            opacity::surface_coverage(flags, model.raw_opacity.get(index).copied());
                        if self.opacity_enabled && indices != [opacity::plain_index(flags); 2] {
                            mesh.opacity.push((mesh.positions.len(), indices));
                        }
                        mesh.quad(
                            &q.points,
                            offset,
                            color,
                            flags,
                            block.emission.max(q.emission),
                        );
                    }
                }
            }
            if block.wire || block.grass_overlay {
                rectangle::combine_layers(&mut mesh.cells, first_cell);
            }
        }
        Ok(mesh)
    }
}
