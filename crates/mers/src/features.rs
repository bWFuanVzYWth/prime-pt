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
/// 存在金属度小于一的可达纹素。
pub const NONMETAL: u32 = 1 << 13;
/// 粗糙度平方可能落在 OpenPBR 的离散反射阈值以下。
pub const DELTA: u32 = 1 << 14;
/// 粗糙度平方可能达到连续反射阈值。
pub const CONTINUOUS: u32 = 1 << 15;
/// 单个样本可产生分数金属度；包括动画端点的凸组合。
pub const MIXED_METAL: u32 = 1 << 16;
/// 仅供 CPU 区分纯介质和混合表面。
pub const NON_DIELECTRIC: u32 = 1 << 30;
/// 可传入命中着色器的全部材质解码能力。静态几何由建网方另外证明。
/// 光学范围保留在资源目录中；BSDF 移到 raygen 后不再用它们区分 SBT 解码记录。
pub const ALL_DECODE: u32 = (STATIC_GEOMETRY - 1) | DIELECTRIC | METALLIC | NONMETAL;
/// 未知纹素的保守可达集合，同时覆盖 CPU 的薄层判定。
pub const ALL: u32 = ALL_DECODE | DELTA | CONTINUOUS | MIXED_METAL | NON_DIELECTRIC;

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
    let mut low = [255u8; 2];
    let mut high = [0u8; 2];
    // GPU 对 MERS 显式 Load 第零级，只对时间做凸插值；空间邻格和 mip 不会参与。
    // 分别包围粗糙度和法线分布的极值，再组合可保守覆盖动画产生的中间值。
    for frame in 0..=last as usize {
        let plane = first + stride * frame;
        for (i, p) in bytes[plane..plane + 4 * area].chunks_exact(4).enumerate() {
            if p[0] != 0 {
                mask |= METALLIC;
            }
            if p[0] != 255 {
                mask |= NONMETAL;
            }
            if p[0] != 0 && p[0] != 255 {
                mask |= MIXED_METAL;
            }
            let distribution = if aux {
                bytes[plane + 4 * area + 4 * i + 2]
            } else {
                0
            };
            for (axis, value) in [p[2], distribution].into_iter().enumerate() {
                low[axis] = low[axis].min(value);
                high[axis] = high[axis].max(value);
            }
            if p[3] != 0 {
                mask |= SUBSURFACE;
            }
        }
    }
    if mask & INTERPOLATED != 0 && mask & METALLIC != 0 && mask & NONMETAL != 0 {
        mask |= MIXED_METAL;
    }
    let alpha = |v: [u8; 2]| {
        v.into_iter()
            .map(|x| (f64::from(x) / 255.).powi(4))
            .sum::<f64>()
            .min(1.)
            .sqrt()
    };
    if alpha(low) < 1.000001e-4 {
        mask |= DELTA;
    }
    if alpha(high) >= 0.999999e-4 {
        mask |= CONTINUOUS;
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
            PRESET
                | AUX
                | NORMAL
                | ANIMATED
                | INTERPOLATED
                | METALLIC
                | NONMETAL
                | SUBSURFACE
                | MIXED_METAL
                | CONTINUOUS
        );
        let capabilities = preset(&bytes);
        bytes[header.len() * 4 + 2] = 0;
        assert_eq!(preset(&bytes), capabilities | DELTA);
    }

    #[test]
    fn binary_nearest_materials_preserve_endpoints_but_animation_can_mix() {
        let mut data: Vec<_> = [2u32, 1, 0, 0, 0, 0, 0, 0, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        data.extend([0, 0, 0, 0, 255, 0, 255, 0]);
        assert_eq!(
            preset(&data),
            PRESET | METALLIC | NONMETAL | DELTA | CONTINUOUS
        );
        data[36] = 127;
        assert_ne!(preset(&data) & MIXED_METAL, 0);
    }
}
