//! 每位表示在可达纹素（含所有动画帧）中可能使用的一项着色能力。
//! 位与 mers.slang 的材质掩码对应。多个 UV 区域和覆盖层取并集。
pub const PRESET: u32 = 1 << 0;
pub const FALLBACK: u32 = 1 << 1;
pub const SUBSURFACE: u32 = 1 << 2;
pub const MASK_EMISSION: u32 = 1 << 3;
pub const AUX: u32 = 1 << 4;
pub const NORMAL: u32 = 1 << 5;
pub const ANIMATED: u32 = 1 << 6;
pub const INTERPOLATED: u32 = 1 << 7;
pub const SCALED: u32 = 1 << 8;
pub const NATIVE_EMISSION: u32 = 1 << 9;
pub const STATIC_GEOMETRY: u32 = 1 << 10;
pub const DIELECTRIC: u32 = 1 << 11;
/// 可达帧中存在非零金属度。纯零材质可以裁去导体分支。
pub const METALLIC: u32 = 1 << 12;
/// 仅供 CPU 区分纯介质和混合表面。
pub const NON_DIELECTRIC: u32 = 1 << 30;
/// 可传入命中着色器的全部材质解码能力。静态几何由建网方另外证明。
pub const ALL_DECODE: u32 = (STATIC_GEOMETRY - 1) | DIELECTRIC | METALLIC;

/// 仅在 CPU 上判断薄层 SSS 是否可达，建好命中键后丢弃。
pub const NONMETAL: u32 = 1 << 31;
/// 未知纹素的保守可达集合，同时覆盖 CPU 的薄层判定。
pub const ALL: u32 = ALL_DECODE | NONMETAL | NON_DIELECTRIC;

/// 帧目录给出动画所能访问的最大帧号，静态预设只含首帧。
pub(super) fn preset(bytes: &[u8]) -> u32 {
    let word = |i: usize| u32::from_le_bytes(bytes[4 * i..4 * i + 4].try_into().unwrap());
    let area = (word(0) * word(1)) as usize;
    let period = word(2) as usize;
    let aux = word(4) != 0;
    let mut mask = PRESET;
    if word(3) != 0 {
        mask |= MASK_EMISSION;
    }
    if aux {
        mask |= AUX;
    }
    if word(5) != 0 {
        mask |= NORMAL;
    }
    if period != 0 {
        mask |= ANIMATED;
    }
    let mut last = 0;
    for i in 0..period {
        let tick = 9 + 3 * i;
        last = last.max(word(tick)).max(word(tick + 1));
        if word(tick + 2) != 0 {
            mask |= INTERPOLATED;
        }
    }
    let first = 4 * (9 + 3 * period);
    let stride = 4 * area * (1 + usize::from(aux));
    for frame in 0..=last as usize {
        for p in bytes[first + stride * frame..first + stride * frame + 4 * area].chunks_exact(4) {
            if p[0] != 0 {
                mask |= METALLIC;
            }
            if p[0] != 255 {
                mask |= NONMETAL;
            }
            if p[3] != 0 {
                mask |= SUBSURFACE;
            }
        }
    }
    mask
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn animation_unions_endpoint_lobes_and_ignores_auxiliary_plane_as_mers() {
        // 两帧均无分数金属纹素，但插值会产生分数金属度。
        let header = [1u32, 1, 1, 0, 1, 1, 0, 0, 0, 0, 1, 0.5f32.to_bits()];
        let mut bytes: Vec<_> = header.into_iter().flat_map(u32::to_le_bytes).collect();
        bytes.extend([0, 0, 3, 0, 0, 0, 0, 255, 255, 0, 150, 1, 0, 0, 0, 255]);
        assert_eq!(
            preset(&bytes),
            PRESET | AUX | NORMAL | ANIMATED | INTERPOLATED | METALLIC | NONMETAL | SUBSURFACE
        );
        let capabilities = preset(&bytes);
        bytes[header.len() * 4 + 2] = 0;
        assert_eq!(preset(&bytes), capabilities);
    }
}
