/// 单层 UV 规则中实际出现的选择和投影方式。
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct UvRule {
    weighted: bool,
    multipart: bool,
    rectangle: bool,
    quad: bool,
}

impl UvRule {
    /// 对加权和 multipart 规则的所有可达叶求并集。输入与 GPU 的夹取边界一致。
    pub fn analyze(words: &[u32], atlas: Option<&mers::Atlas>) -> Option<(Self, usize, u32)> {
        let mut mask = 0;
        let (shape, len) = Self::scan(words, |leaf| {
            let Some(atlas) = atlas else {
                return;
            };
            let (lo, hi) = if leaf[1] & 2 != 0 {
                let unpack = |v: u32| [(v & 65535) as i32, (v >> 16) as i32];
                let a = unpack(leaf[2]);
                let b = unpack(leaf[3]);
                (
                    std::array::from_fn(|i| a[i].min(b[i])),
                    std::array::from_fn(|i| a[i].max(b[i]) - 1),
                )
            } else {
                (
                    [leaf[2] as i32, leaf[3] as i32],
                    [leaf[4] as i32, leaf[5] as i32],
                )
            };
            mask |= atlas.block_features(lo, hi);
        })?;
        Some((shape, len, mask))
    }
    fn mask(self) -> u32 {
        u32::from(self.weighted)
            | (u32::from(self.multipart) << 1)
            | (u32::from(self.rectangle) << 2)
            | (u32::from(self.quad) << 3)
    }

    const EMPTY: Self = Self {
        weighted: false,
        multipart: false,
        rectangle: false,
        quad: false,
    };
    /// 两个像素对齐的矩形端点。
    pub const RECTANGLE: Self = Self {
        rectangle: true,
        ..Self::EMPTY
    };
    /// 四个任意纹素坐标。
    pub const QUAD: Self = Self {
        quad: true,
        ..Self::EMPTY
    };

    /// 从先序编码读取一棵树，返回可达操作及所占字数。加权表的偏移相对本节点。
    pub fn read(words: &[u32]) -> Option<(Self, usize)> {
        Self::scan(words, |_| {})
    }

    fn scan(words: &[u32], mut leaf: impl FnMut(&[u32])) -> Option<(Self, usize)> {
        let mut shape = Self::EMPTY;
        let mut cursor = 0;
        let mut siblings = Vec::new();
        loop {
            let node = words.get(cursor..)?;
            match *node.first()? {
                0 => {
                    let len = if node.get(1)? & 2 != 0 {
                        shape.rectangle = true;
                        4
                    } else {
                        shape.quad = true;
                        14
                    };
                    leaf(node.get(..len)?);
                    cursor += len;
                    match siblings.pop() {
                        Some(next) if next == cursor => (),
                        Some(_) => return None,
                        None => return Some((shape, cursor)),
                    }
                }
                1 => {
                    let header = *node.get(3)? as usize;
                    let branches = node.get(2..header)?;
                    if header < 4
                        || header % 2 != 0
                        || node[1] == 0
                        || branches[branches.len() - 2] != node[1]
                    {
                        return None;
                    }
                    for pair in branches[2..].rchunks_exact(2) {
                        siblings.push(cursor.checked_add(pair[1] as usize)?);
                    }
                    cursor += header;
                    shape.weighted = true;
                }
                2 => {
                    cursor += 1;
                    shape.multipart = true;
                }
                _ => return None,
            }
        }
    }
}

#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Source {
    Block = 0,
    Tiled = 1,
    Particle = 2,
    Bone = 3,
}

/// 可共用一个 closest-hit 的表面解码方式。坐标、颜色和纹理地址由 quad 属性提供。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct DecodeKey {
    material: u32,
    source: Source,
    base: UvRule,
    overlay: Option<UvRule>,
}
impl DecodeKey {
    /// any-hit 解码 UV 和覆盖率时使用的键前缀。
    pub const UV_CONSTANTS: usize = 3;
    /// 顶点 UV 与方块图集。
    pub const BLOCK: Self = Self {
        material: mers::features::ALL_DECODE,
        source: Source::Block,
        base: UvRule::EMPTY,
        overlay: None,
    };
    /// 粒子属性表指定 UV 和图集。
    pub const PARTICLE: Self = Self {
        source: Source::Particle,
        ..Self::BLOCK
    };
    /// 骨骼实例指定皮肤和乘色。
    pub const BONE: Self = Self {
        material: mers::features::FALLBACK | mers::features::NATIVE_EMISSION,
        source: Source::Bone,
        ..Self::BLOCK
    };

    /// 物品沿用骨骼变换，纹理引用方块／物品图集并解码完整 MERS 子集。
    pub const ITEM: Self = Self {
        material: mers::features::ALL_DECODE,
        ..Self::BONE
    };

    /// 底图与可选贴层分别裁剪随机选择和 UV 投影。
    pub fn tiled(base: UvRule, overlay: Option<UvRule>) -> Self {
        Self {
            material: mers::features::ALL_DECODE,
            source: Source::Tiled,
            base,
            overlay,
        }
    }

    /// 同一几何解码的保守记录可承接目录建立后出现的几何组合。
    pub fn generic(mut self) -> Self {
        if self.source != Source::Bone {
            self.material = mers::features::ALL_DECODE;
        }
        self
    }

    /// 几何厚度和原生发光在建网时已确定，直接消去不可达的材质分量。
    pub fn with_material(mut self, mut mask: u32, thin: bool, native_light: bool) -> Self {
        if !thin || mask & mers::features::NONMETAL == 0 {
            mask &= !mers::features::SUBSURFACE;
        }
        if native_light {
            mask |= mers::features::NATIVE_EMISSION;
        }
        self.material = (mask & mers::features::ALL_DECODE) | mers::features::STATIC_GEOMETRY;
        self
    }
    /// 与 surface.slang 的 FIXED_RECT 一致，决定 GPU 属性列的物理布局。
    pub fn fixed_rectangle(self) -> bool {
        self.source == Source::Tiled && self.base == UvRule::RECTANGLE && self.overlay.is_none()
    }

    /// 该组任一纹素可能自发光。保守键同时允许原生发光和预设发光。
    pub fn may_emit(self) -> bool {
        self.material & (mers::features::NATIVE_EMISSION | mers::features::MASK_EMISSION) != 0
    }

    /// 建灯时是否需要查询 MERS 预设的发光上界。
    pub fn may_emit_from_preset(self) -> bool {
        self.material & mers::features::MASK_EMISSION != 0
    }
    /// 固定矩形只有纯静态、无附加平面的预设可缓存 MERS 纹素寻址。
    pub fn direct_mers(self) -> bool {
        use mers::features::{
            ANIMATED, AUX, FALLBACK, MASK_EMISSION, PRESET, SCALED, STATIC_GEOMETRY,
        };
        let required = STATIC_GEOMETRY | PRESET;
        self.material & required == required
            && self.material & (FALLBACK | AUX | ANIMATED | SCALED | MASK_EMISSION) == 0
    }
    /// SpecId 0、1、2 对应来源、底层 UV 和贴层 UV。SpecId 3 仅供 Realtime PT 的 closest-hit 解码材质。
    pub fn constants(self) -> [u32; 4] {
        [
            self.source as u32,
            self.base.mask(),
            self.overlay.map_or(u32::MAX, UvRule::mask),
            self.material,
        ]
    }

    /// 从矩形引用的规则读取底图及可选贴层，并返回完整规则所占字数。
    pub fn read_tile(words: &[u32], overlay: bool) -> Option<(Self, usize)> {
        Self::analyze_tile(words, overlay, None).map(|(key, len, _)| (key, len))
    }

    /// 同一次遍历验证规则布局并合并底图与贴层所有可达预设。
    pub fn analyze_tile(
        words: &[u32],
        overlay: bool,
        atlas: Option<&mers::Atlas>,
    ) -> Option<(Self, usize, u32)> {
        let (top, offset, top_mask) = if overlay {
            let offset = *words.first()? as usize;
            let (top, len, mask) = UvRule::analyze(words.get(2..offset)?, atlas)?;
            if len + 2 != offset {
                return None;
            }
            (Some(top), offset, mask)
        } else {
            (None, 0, 0)
        };
        let (base, len, base_mask) = UvRule::analyze(words.get(offset..)?, atlas)?;
        Some((Self::tiled(base, top), offset + len, top_mask | base_mask))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn optical_ranges_do_not_duplicate_surface_decode_records() {
        use mers::features::*;
        let decode = PRESET | METALLIC | NONMETAL;
        let key = |mask| DecodeKey::BLOCK.with_material(mask, true, false);
        assert_eq!(key(decode), key(decode | DELTA | CONTINUOUS | MIXED_METAL));
        assert_ne!(key(decode), key(PRESET | METALLIC));
        assert_eq!(
            ALL & (DELTA | CONTINUOUS | MIXED_METAL),
            DELTA | CONTINUOUS | MIXED_METAL
        );
    }

    #[test]
    fn material_capabilities_follow_geometry_and_all_uv_leaves() {
        use mers::features::*;
        let id = b"minecraft:block/oak_leaves";
        let mut packet: Vec<_> = [2u32, 1, 1, 0, 0, 1, 1, id.len() as u32]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        packet.extend(id);
        packet.extend([1u32, 1, 0].into_iter().flat_map(u32::to_le_bytes));
        let atlas = mers::material_resources(&packet).unwrap();
        let left = atlas.block_features([0, 0], [0, 0]);
        assert_eq!(
            left & (PRESET | FALLBACK | SUBSURFACE | NONMETAL),
            PRESET | SUBSURFACE | NONMETAL
        );
        // 翻转的第一叶只能读预设，第二叶只能读未注册的右半图集。
        let both = [1, 2, 1, 6, 2, 10, 0, 2, 65537, 0, 0, 2, 1, 65538];
        assert_eq!(
            UvRule::analyze(&both, Some(&atlas)).map(|(_, _, mask)| mask),
            Some(left | FALLBACK)
        );
        assert_eq!(atlas.quad_features([[0.5, 0.5]; 4]), left | FALLBACK);
        let thin = DecodeKey::BLOCK.with_material(left, true, false);
        let thick = DecodeKey::BLOCK.with_material(left, false, true);
        assert_eq!(thin.material, (left & ALL_DECODE) | STATIC_GEOMETRY);
        assert_eq!(
            thick.material,
            (left & ALL_DECODE & !SUBSURFACE) | STATIC_GEOMETRY | NATIVE_EMISSION
        );
        assert_eq!(thin.generic(), thick.generic());
        assert_eq!(
            DecodeKey::BLOCK.with_material(ALL, true, false).material,
            ALL_DECODE | STATIC_GEOMETRY
        );
        let metal = DecodeKey::BLOCK.with_material(PRESET | SUBSURFACE, true, false);
        assert_eq!(metal.material, PRESET | STATIC_GEOMETRY);
        assert_ne!(
            metal,
            DecodeKey::BLOCK.with_material(PRESET | NONMETAL, true, false)
        );
    }

    #[test]
    fn overlay_uses_its_own_projection_and_nested_model_choices() {
        // 贴层 multipart -> weighted -> {rect,quad}，底层只有一个固定矩形。
        let mut rule = vec![27, 0xffffff, 2, 1, 4, 1, 6, 4, 10, 0, 2, 0, 0];
        rule.extend([0; 14]);
        rule.extend([0, 2, 10, 20]);
        let (key, len) = DecodeKey::read_tile(&rule, true).unwrap();
        assert_eq!(len, 31);
        assert_eq!(key.constants(), [1, 4, 15, mers::features::ALL_DECODE]);
        // 分支偏移必须落在叶边界；shader 不能从纹素坐标处开始解码。
        rule[8] = 9;
        assert_eq!(DecodeKey::read_tile(&rule, true), None);
    }
}
