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
struct ModelQuad {
    face: u32,
    tint: u32,
    cutout: u32,
    points: [[f32; 5]; 4],
}
#[derive(Default)]
struct Mesh {
    triangles: Vec<[[f32; 4]; 3]>,
    attributes: Vec<u8>,
}
impl Mesh {
    fn quad(&mut self, points: &[[f32; 5]; 4], offset: [f32; 3], rgb: u32, cutout: u32) {
        let p = points.map(|v| [v[0] + offset[0], v[1] + offset[1], v[2] + offset[2], 0.]);
        self.triangles
            .extend([[p[0], p[1], p[2]], [p[0], p[2], p[3]]]);
        for v in points {
            self.attributes.extend(bytemuck::cast_slice(&v[3..]));
        }
        for shift in [16, 8, 0] {
            self.attributes
                .extend((((rgb >> shift) & 255) as f32 / 255.).to_le_bytes());
        }
        self.attributes.extend(cutout.to_le_bytes());
    }
}

#[derive(Default)]
pub struct Terrain {
    states: HashMap<u32, state::Block>,
    parts: Vec<Vec<ModelQuad>>,
    faces: HashMap<(u32, u32), u32>,
    size: [u32; 2],
    pub batch: VirtualSection,
}
impl Terrain {
    /// 解码资源增量并重建快照涉及的 section。
    pub fn apply(&mut self, packet: &[u8]) -> Result<()> {
        let mut r = Reader(packet);
        let width = r.word()?;
        if width != 0 {
            let height = r.word()?;
            self.states.clear();
            self.parts.clear();
            self.faces.clear();
            self.size = [width, height];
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
            self.parts.push(model);
        }
        let mut faces = r.sub()?;
        while !faces.0.is_empty() {
            self.faces
                .insert((faces.word()?, faces.word()?), faces.word()?);
        }
        while !r.0.is_empty() {
            let slot = r.word()? as usize;
            if slot >= 64 {
                return Err("invalid section slot");
            }
            let mesh = match r.word()? {
                0 => Mesh::default(),
                1 => self.section(&mut r, slot)?,
                _ => return Err("invalid section kind"),
            };
            self.batch.replace(slot, mesh);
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

    fn section(&self, r: &mut Reader<'_>, slot: usize) -> Result<Mesh> {
        let cutout_leaves = r.word()? != 0;
        let absolute = [r.word()? as i32, r.word()? as i32, r.word()? as i32];
        let grid = r.take(18 * 18 * 18 * 4)?;
        let state = |i: usize| u32::from_le_bytes(grid[i * 4..i * 4 + 4].try_into().unwrap());
        let biomes = tint::BiomeLayers::read(r)?;
        let origin = [slot & 3, slot >> 4, slot >> 2 & 3].map(|v| (v * 16) as f32);
        let mut mesh = Mesh::default();
        let mut parts = Vec::new();
        for pos in 0..4096 {
            let at = [pos & 15, pos >> 8, pos >> 4 & 15];
            let [x, y, z] = at;
            let cell = ((y + 1) * 18 + z + 1) * 18 + x + 1;
            let id = state(cell);
            let block = self.states.get(&id).ok_or("missing block state")?;
            let local = std::array::from_fn(|i| origin[i] + at[i] as f32);
            if block.fluid.kind != 0 {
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
            let seed =
                model::position_seed(std::array::from_fn(|i| world[i] + block.seed_delta[i]));
            parts.clear();
            block
                .model
                .collect(&mut model::LegacyRandom::new(seed), &mut parts);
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
                mask |= self.faces.get(&(id, state(n))).ok_or("missing face rule")? & (1 << face);
            }
            // ModelBlockRenderer.forceOpaque 对关闭 cutoutLeaves 的树叶禁用 alpha 裁切。
            for &part in &parts {
                for q in self.parts.get(part as usize).ok_or("unknown model part")? {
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
    /// 用所有已缓存的子网格生成一次完整的 BLAS 发布输入。
    pub fn pack(&self) -> Result<(Vec<[[f32; 4]; 3]>, Vec<u8>)> {
        self.batch.pack(self.size)
    }
}
