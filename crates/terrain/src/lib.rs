//! 消费一次性捕获的 section 与邻域状态。原版模型部件、状态对遮挡规则和图集按资源世代共享。
mod fluid;
mod model;
mod virtual_section;
pub use virtual_section::VirtualSection;
mod state;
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
    face: u32,
    tint: u32,
    cutout: u32,
    points: [[f32; 5]; 4],
}
/// 与 BLAS 图元顺序一致的三列。每个 quad 的四个 xyz 共 48 B，属性保留原始 UV 与 RGB8。
#[derive(Default)]
struct Mesh {
    positions: Vec<[[f32; 3]; 4]>,
    uv: Vec<[[f32; 2]; 4]>,
    colors: Vec<u32>,
}
impl Mesh {
    fn quad(&mut self, points: &[[f32; 5]; 4], offset: [f32; 3], rgb: u32, cutout: u32) {
        self.positions
            .push(points.map(|v| std::array::from_fn(|i| v[i] + offset[i])));
        self.uv.push(points.map(|v| [v[3], v[4]]));
        self.colors.push((rgb & 0xffffff) | (cutout << 24));
    }
}

/// 资源表保存完整部件的可见面集合。模板只使用资源代内固定的 UV、裁切和乘色。
struct Part {
    quads: Vec<ModelQuad>,
    faces: u32,
    untinted: bool,
}
impl Part {
    fn new(quads: Vec<ModelQuad>) -> Self {
        let faces = quads.iter().fold(0, |mask, q| mask | 1 << q.face);
        let untinted = quads.iter().all(|q| q.tint == u32::MAX);
        Self {
            quads,
            faces,
            untinted,
        }
    }
}

/// 工作线程只处理本次调用借入的 section，所有结果在返回宿主前收齐。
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
    workers: Option<MeshWorkers>,
    states: HashMap<u32, state::Block>,
    parts: Vec<Part>,
    faces: HashMap<(u32, u32), u32>,
}
impl Terrain {
    /// 以资源代内固定的递增编号枚举所有可独立放置的非空无染色部件。
    pub fn untinted_part_ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.parts
            .iter()
            .enumerate()
            .filter(|(_, p)| p.untinted && !p.quads.is_empty())
            .map(|(i, _)| i as u32)
    }
    /// 借用烘焙部件的局部顶点及 cutout 标志，借用期内目录保持有效。
    pub fn untinted_quads(
        &self,
        id: u32,
    ) -> Result<impl ExactSizeIterator<Item = (&[[f32; 5]; 4], u32)>> {
        let part = self
            .parts
            .get(id as usize)
            .filter(|p| p.untinted)
            .ok_or("invalid untinted part")?;
        Ok(part.quads.iter().map(|q| (&q.points, q.cutout)))
    }
    /// 对应 FallingBlockRenderer 的 randomSeedPos。只返回当前可共享的完整模型部件。
    pub fn parts_at(&self, id: u32, pos: [i32; 3], out: &mut Vec<u32>) -> Result<()> {
        let block = self.states.get(&id).ok_or("unknown block state")?;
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
    pub fn apply(
        &mut self,
        packet: &[u8],
        batch: &mut VirtualSection,
        mut mask: u64,
    ) -> Result<()> {
        let mut r = Reader(packet);
        let width = r.word()?;
        if width != 0 {
            if r.word()? == 0 {
                return Err("invalid atlas height");
            }
            self.states.clear();
            self.parts.clear();
            self.faces.clear();
        }
        let mut states = r.sub()?;
        while !states.0.is_empty() {
            let id = states.word()?;
            self.states.insert(id, state::Block::read(&mut states)?);
        }
        let mut parts = r.sub()?;
        while !parts.0.is_empty() {
            let mut model = Vec::new();
            for _ in 0..parts.word()? {
                let face = parts.word()?;
                let tint = parts.word()?;
                let cutout = parts.word()?;
                if face > 6 || cutout > 1 {
                    return Err("invalid model face");
                }
                model.push(ModelQuad {
                    face,
                    tint,
                    cutout,
                    points: parts.points()?,
                });
            }
            self.parts.push(Part::new(model));
        }
        let mut faces = r.sub()?;
        while !faces.0.is_empty() {
            self.faces
                .insert((faces.word()?, faces.word()?), faces.word()?);
        }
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
        if parallel && self.workers.is_none() {
            self.workers = Some(MeshWorkers::new()?);
        }
        let build = |(slot, snapshot): (usize, Option<Snapshot>)| -> Result<_> {
            let mesh = match snapshot {
                Some(snapshot) => self.section(snapshot, slot)?,
                None => Mesh::default(),
            };
            Ok((slot, mesh))
        };
        let meshes: Vec<_> = if parallel {
            use rayon::prelude::*;
            self.workers
                .as_ref()
                .unwrap()
                .pool
                .as_ref()
                .unwrap()
                .install(|| sections.into_par_iter().map(build).collect::<Result<_>>())?
        } else {
            sections.into_iter().map(build).collect::<Result<_>>()?
        };
        for (slot, mesh) in meshes {
            batch.replace(slot, mesh);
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
            *neighbor = self.states.get(&id).ok_or("missing fluid neighbor")?.fluid;
        }
        Ok(neighbors)
    }

    fn section(&self, snapshot: Snapshot, slot: usize) -> Result<Mesh> {
        let Snapshot {
            cutout_leaves,
            absolute,
            grid,
            biomes,
        } = snapshot;
        let state = |i: usize| u32::from_le_bytes(grid[i * 4..i * 4 + 4].try_into().unwrap());
        let origin = [slot & 3, slot >> 4, slot >> 2 & 3].map(|v| (v * 16) as f32);
        let mut mesh = Mesh::default();
        let mut parts = Vec::new();
        let mut pairs = [(u32::MAX, u32::MAX, 0u32); 256];
        for pos in 0..4096 {
            let at = [pos & 15, pos >> 8, pos >> 4 & 15];
            let [x, y, z] = at;
            let cell = ((y + 1) * 18 + z + 1) * 18 + x + 1;
            let id = state(cell);
            let block = self.states.get(&id).ok_or("missing block state")?;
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
                fluid::emit(&cells, local, rgb, &mut mesh)?;
            }
            if matches!(block.model, model::Model::Empty) {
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
            let neighbors = [
                cell - 324,
                cell + 324,
                cell - 18,
                cell + 18,
                cell - 1,
                cell + 1,
            ];
            let mut mask = 1 << 6;
            for (face, n) in neighbors.into_iter().enumerate() {
                let other = state(n);
                let entry = &mut pairs[(id.wrapping_mul(31).wrapping_add(other) & 255) as usize];
                if (entry.0, entry.1) != (id, other) {
                    *entry = (
                        id,
                        other,
                        *self.faces.get(&(id, other)).ok_or("missing face rule")?,
                    );
                }
                mask |= entry.2 & (1 << face);
            }
            // ModelBlockRenderer.forceOpaque 对关闭 cutoutLeaves 的树叶禁用 alpha 裁切。
            for &part in selected {
                let model = self.parts.get(part as usize).ok_or("unknown model part")?;
                if model.faces & mask == 0 {
                    continue;
                }
                for q in &model.quads {
                    if mask & (1 << q.face) == 0 {
                        continue;
                    }
                    let color = block.tint.color(q.tint, at, &biomes)?;
                    mesh.quad(
                        &q.points,
                        offset,
                        color,
                        if block.leaves && !cutout_leaves {
                            0
                        } else {
                            q.cutout
                        },
                    );
                }
            }
        }
        Ok(mesh)
    }
}
