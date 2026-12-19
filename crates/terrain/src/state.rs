//! 从方块注册属性、原版状态和烘焙模型建立可跨 section 复用的规则。
use super::{Reader, Result, fluid, model::Model, tint::Tint};

/// 原版注册 ID 是连续的；旧资源包允许乱序安装及稀疏 ID。
#[derive(Default)]
pub(super) struct States {
    dense: Vec<Block>,
    sparse: std::collections::HashMap<u32, Block>,
}
impl States {
    pub(super) fn get(&self, id: u32) -> Option<&Block> {
        self.dense.get(id as usize).or_else(|| self.sparse.get(&id))
    }
    pub(super) fn get_mut(&mut self, id: u32) -> Option<&mut Block> {
        self.dense
            .get_mut(id as usize)
            .or_else(|| self.sparse.get_mut(&id))
    }
    pub(super) fn values(&self) -> impl Iterator<Item = &Block> {
        self.dense.iter().chain(self.sparse.values())
    }
    pub(super) fn insert(&mut self, id: u32, block: Block) {
        if let Some(old) = self.dense.get_mut(id as usize) {
            *old = block;
        } else if id as usize == self.dense.len() {
            self.dense.push(block);
            while !self.sparse.is_empty()
                && let Some(next) = self.sparse.remove(&(self.dense.len() as u32))
            {
                self.dense.push(next);
            }
        } else {
            self.sparse.insert(id, block);
        }
    }
}

pub(super) struct Block {
    pub emission: u8,
    pub glass: bool,
    /// 整格玻璃各外壁的光学目录采样点，按相邻发光面的朝向索引。
    pub light_media: Option<Box<[u32; 6]>>,
    pub glass_pane: bool,
    pub nested: bool,
    pub wet_pane: bool,
    pub grass_overlay: bool,
    pub wire: bool,
    pub force_cutout: bool,
    pub rules: std::collections::BTreeMap<u32, Vec<u32>>,
    pub fluid: fluid::State,
    pub model: Model,
    pub face_cells: Option<Box<super::rectangle::FaceCells>>,
    pub fixed_parts: Option<Vec<u32>>,
    pub leaves: bool,
    pub thin: bool,
    pub seed_delta: [i32; 3],
    pub horizontal: f32,
    pub vertical: f32,
    pub tint: Tint,
}
impl Block {
    pub(super) fn read(r: &mut Reader) -> Result<Self> {
        let kind = r.word()?;
        let amount = r.word()?;
        let emission = u8::try_from(r.word()?)
            .ok()
            .filter(|l| *l <= 15)
            .ok_or("invalid block light level")?;
        let name = r.sub()?;
        let name = std::str::from_utf8(name.0).map_err(|_| "invalid block name")?;
        let name = name.strip_prefix("minecraft:").unwrap_or(name);
        let solid = r.word()? != 0;
        // FlowingFluid.getFlow 在 26.2 查询 blocksMotion()，26.3 改用 BLOCKS_FLUID_FLOW 标签。
        let blocks_flow = r.word()? != 0;
        let transparent = r.word()? != 0;
        let leaves = r.word()? != 0;
        let has_offset = r.word()? != 0;
        let speleothem = r.word()? != 0;
        let double_height = r.word()? != 0;
        let upper = r.word()? != 0;
        let foot = r.word()? != 0;
        let facing = r.word()?;
        let power = r.word()?;
        let age = r.word()?;
        let mut cover = [0.; 6];
        for (face, height) in cover.iter_mut().enumerate() {
            *height = read_cover(r, face)?;
        }
        let mut sprites = [[0.; 4]; 3];
        if kind != 0 {
            for sprite in &mut sprites {
                for v in sprite {
                    *v = r.float()?;
                }
            }
        }
        let fluid = fluid::State {
            open: 0,
            kind,
            amount,
            solid,
            blocks_flow,
            overlay: transparent || leaves,
            cover,
            sprites,
        };
        // 26.2 DoorBlock、DoublePlantBlock 和 BedBlock.getSeed（26.3 移到 AbstractBedBlock） 共享另一半的位置。
        let seed_delta = if double_height && upper {
            [0, -1, 0]
        } else if foot {
            match facing {
                2 => [0, 0, -1],
                3 => [0, 0, 1],
                4 => [-1, 0, 0],
                5 => [1, 0, 0],
                _ => return Err("invalid bed facing"),
            }
        } else {
            [0; 3]
        };
        let horizontal = if !has_offset {
            0.
        } else if speleothem {
            0.125
        } else {
            0.25
        };
        let vertical = match name {
            "small_dripleaf" => 0.1,
            "short_grass" | "fern" | "short_dry_grass" | "tall_dry_grass" => 0.2,
            _ => 0.,
        };
        let model = Model::read(r)?;
        let fixed_parts = (!model.needs_seed()).then(|| {
            let mut parts = Vec::new();
            model.all_parts(&mut parts);
            parts
        });
        Ok(Self {
            emission,
            light_media: None,
            glass: name == "glass" || name.ends_with("_glass"),
            wet_pane: false,
            nested: matches!(name, "honey_block" | "slime_block"),
            glass_pane: name == "glass_pane" || name.ends_with("_glass_pane"),
            thin: leaves
                || matches!(
                    name,
                    "short_grass"
                        | "tall_grass"
                        | "fern"
                        | "large_fern"
                        | "seagrass"
                        | "tall_seagrass"
                        | "short_dry_grass"
                        | "tall_dry_grass"
                        | "dandelion"
                        | "poppy"
                        | "blue_orchid"
                        | "allium"
                        | "azure_bluet"
                        | "red_tulip"
                        | "orange_tulip"
                        | "white_tulip"
                        | "pink_tulip"
                        | "oxeye_daisy"
                        | "cornflower"
                        | "lily_of_the_valley"
                        | "wither_rose"
                        | "sunflower"
                        | "lilac"
                        | "rose_bush"
                        | "peony"
                        | "torchflower"
                        | "pitcher_plant"
                        | "wildflowers"
                        | "pink_petals"
                        | "spore_blossom"
                        | "flowering_azalea"
                        | "azalea"
                        | "wheat"
                        | "carrots"
                        | "potatoes"
                        | "beetroots"
                        | "nether_wart"
                        | "torchflower_crop"
                        | "pitcher_crop"
                        | "melon_stem"
                        | "attached_melon_stem"
                        | "pumpkin_stem"
                        | "attached_pumpkin_stem"
                        | "sweet_berry_bush"
                        | "sugar_cane"
                        | "cocoa"
                        | "kelp"
                        | "kelp_plant"
                        | "vine"
                        | "cave_vines"
                        | "cave_vines_plant"
                        | "weeping_vines"
                        | "weeping_vines_plant"
                        | "twisting_vines"
                        | "twisting_vines_plant"
                        | "big_dripleaf"
                        | "big_dripleaf_stem"
                        | "small_dripleaf"
                        | "lily_pad"
                        | "hanging_roots"
                        | "mangrove_propagule"
                        | "pale_hanging_moss"
                        | "bush"
                        | "firefly_bush"
                        | "dead_bush"
                        | "leaf_litter"
                        | "oak_sapling"
                        | "spruce_sapling"
                        | "birch_sapling"
                        | "jungle_sapling"
                        | "acacia_sapling"
                        | "dark_oak_sapling"
                        | "cherry_sapling"
                        | "pale_oak_sapling"
                ),
            grass_overlay: name == "grass_block",
            wire: name == "redstone_wire",
            force_cutout: matches!(
                name,
                "redstone_wire" | "redstone_torch" | "redstone_wall_torch"
            ),
            rules: Default::default(),
            fluid,
            model,
            face_cells: None,
            fixed_parts,
            leaves,
            seed_delta,
            horizontal,
            vertical,
            tint: Tint::for_block(name, upper, power, age),
        })
    }
}

// 对应 Shapes.block() 减去 getFaceOcclusionShape 的最低空隙。
// 每个矩形边缘把投影分成覆盖不变的条带，再合并该条带中的水平区间。
fn read_cover(r: &mut Reader, face: usize) -> Result<f32> {
    let (u, v) = match face {
        0 | 1 => (0, 2),
        2 | 3 => (0, 1),
        _ => (2, 1),
    };
    let mut rects = Vec::new();
    let mut levels = vec![0., 1.];
    for _ in 0..r.word()? {
        let mut b = [0.; 6];
        for a in &mut b {
            *a = r.float()?.clamp(0., 1.);
        }
        rects.push([b[u], b[u + 3], b[v], b[v + 3]]);
        levels.extend([b[v], b[v + 3]]);
    }
    levels.sort_by(f32::total_cmp);
    levels.dedup();
    for band in levels.windows(2) {
        let mut spans: Vec<_> = rects
            .iter()
            .filter(|s| s[2] <= band[0] && s[3] >= band[1])
            .map(|s| (s[0], s[1]))
            .collect();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut end = 0f32;
        for (lo, hi) in spans {
            if lo > end {
                break;
            }
            end = end.max(hi);
        }
        if end < 1. {
            return Ok(if face < 2 { 0. } else { band[0] });
        }
    }
    Ok(1.)
}
