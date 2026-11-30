/// 单层 UV 规则中实际出现的选择和投影方式。
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct UvRule {
    weighted: bool,
    multipart: bool,
    rectangle: bool,
    quad: bool,
}

impl UvRule {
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
        let mut shape = Self::EMPTY;
        let mut cursor = 0;
        let mut siblings = Vec::new();
        loop {
            let node = words.get(cursor..)?;
            match *node.first()? {
                0 => {
                    let rectangular = node.get(1)? & 2 != 0;
                    if rectangular {
                        shape.rectangle = true;
                        cursor += 4;
                    } else {
                        shape.quad = true;
                        cursor += 14;
                    }
                    if cursor > words.len() {
                        return None;
                    }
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
    source: Source,
    base: UvRule,
    overlay: Option<UvRule>,
}
impl DecodeKey {
    /// 顶点 UV 与方块图集。
    pub const BLOCK: Self = Self {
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
        source: Source::Bone,
        ..Self::BLOCK
    };

    /// 底图与可选贴层分别裁剪随机选择和 UV 投影。
    pub fn tiled(base: UvRule, overlay: Option<UvRule>) -> Self {
        Self {
            source: Source::Tiled,
            base,
            overlay,
        }
    }

    /// Vulkan 特化常量按 SpecId 排列，分别为来源、贴层开关、底图和贴层的 UV 能力。
    pub fn constants(self) -> [u32; 10] {
        let base = self.base;
        let top = self.overlay.unwrap_or_default();
        [
            self.source as u32,
            self.overlay.is_some() as u32,
            base.weighted as u32,
            base.multipart as u32,
            base.rectangle as u32,
            base.quad as u32,
            top.weighted as u32,
            top.multipart as u32,
            top.rectangle as u32,
            top.quad as u32,
        ]
    }

    /// 从矩形引用的规则读取底图及可选贴层，并返回完整规则所占字数。
    pub fn read_tile(words: &[u32], overlay: bool) -> Option<(Self, usize)> {
        let (top, offset) = if overlay {
            let offset = *words.first()? as usize;
            let (top, len) = UvRule::read(words.get(2..offset)?)?;
            if len + 2 != offset {
                return None;
            }
            (Some(top), offset)
        } else {
            (None, 0)
        };
        let (base, len) = UvRule::read(words.get(offset..)?)?;
        Some((Self::tiled(base, top), offset + len))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_uses_its_own_projection_and_nested_model_choices() {
        // 贴层 multipart -> weighted -> {rect,quad}，底层只有一个固定矩形。
        let mut rule = vec![27, 0xffffff, 2, 1, 4, 1, 6, 4, 10, 0, 2, 0, 0];
        rule.extend([0; 14]);
        rule.extend([0, 2, 10, 20]);
        let (key, len) = DecodeKey::read_tile(&rule, true).unwrap();
        assert_eq!(len, 31);
        assert_eq!(key.constants(), [1, 1, 0, 0, 1, 0, 1, 1, 1, 1]);
        // 分支偏移必须落在叶边界；shader 不能从纹素坐标处开始解码。
        rule[8] = 9;
        assert_eq!(DecodeKey::read_tile(&rule, true), None);
    }
}
