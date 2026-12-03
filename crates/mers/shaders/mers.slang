module mers;

namespace mers {
// 与 features.rs 共享位布局。ALL 用于没有静态几何证明的命中。
public static const uint PRESET = 1u << 0;
public static const uint FALLBACK = 1u << 1;
public static const uint SUBSURFACE = 1u << 2;
public static const uint MASK_EMISSION = 1u << 3;
public static const uint AUX = 1u << 4;
public static const uint NORMAL = 1u << 5;
public static const uint ANIMATED = 1u << 6;
public static const uint INTERPOLATED = 1u << 7;
public static const uint SCALED = 1u << 8;
public static const uint NATIVE_EMISSION = 1u << 9;
public static const uint STATIC_GEOMETRY = 1u << 10;
public static const uint DIELECTRIC = 1u << 11;
public static const uint METALLIC = 1u << 12;
public static const uint NONMETAL = 1u << 13;
public static const uint DELTA = 1u << 14;
public static const uint CONTINUOUS = 1u << 15;
public static const uint MIXED_METAL = 1u << 16;
public static const uint ALL =
    (STATIC_GEOMETRY - 1) | DIELECTRIC | METALLIC | NONMETAL | DELTA | CONTINUOUS | MIXED_METAL;

public struct Sample {
    public float4 channels;
    public float4 auxiliary;
    public float emission_max;
    public float emission_mean;
    public bool has_normal;
    public bool valid;
};

func unpack(uint v) -> float4 {
    return float4(v & 255u, (v >> 8) & 255u, (v >> 16) & 255u, v >> 24) / 255.;
}
/// 解码同代静态预设的单一 MERS 平面。
public func direct_sample(uint channels) -> Sample {
    Sample result = {};
    result.channels = unpack(channels);
    result.auxiliary = float4(128, 128, 0, 85) / 255.;
    result.valid = true;
    return result;
}
func pair(uint v) -> uint2 {
    return uint2(v & 65535u, v >> 16);
}

/// 阴影确认可见后只查询发光；动画帧跨度仍包含资源实际拥有的附加平面。
public func lookup<let emission_only : bool = false>(uint *data, uint2 pixel, uint source,
                                                     uint2 ticks, uint coverage,
                                                     uint features = ALL) -> Sample {
    Sample result = {};
    if ((features & PRESET) == 0 || (source != 0 && source != 2))
        return result;
    let slot = source == 0 ? 1u : 4u;
    let cell = pixel >> data[slot + 2];
    let index = data[data[slot] + cell.y * data[slot + 1] + cell.x];
    if ((features & FALLBACK) != 0 && index == 0)
        return result;
    let rect = data + index;
    let preset = data + data[0] + rect[0];
    if (emission_only && preset[3] == 0)
        return result;
    let size = uint2(preset[0], preset[1]);
    var local = pixel - pair(rect[1]);
    if ((features & SCALED) != 0 && rect[2] != 0)
        local = local * size / pair(rect[2]);
    let period = (features & ANIMATED) != 0 ? preset[2] : 0;
    let has_aux = (features & AUX) != 0 && preset[4] != 0;
    let area = size.x * size.y;
    let stride = has_aux ? area * 2 : area;
    let planes = preset + 9 + period * 3 + local.y * size.x + local.x;
    uint first = 0, next = 0;
    float blend = 0;
    if (period != 0) {
        let clock = source == 0 ? ticks.x : ticks.y;
        let step = preset + 9 + 3 * (clock % period);
        first = step[0] * stride;
        next = step[1] * stride;
        blend = asfloat(step[2]);
    }
    result.channels = unpack(planes[first]);
    if (!emission_only)
        result.auxiliary = has_aux ? unpack(planes[first + area]) : float4(128, 128, 0, 85) / 255.;
    if ((features & INTERPOLATED) != 0 && blend > 0) {
        result.channels = lerp(result.channels, unpack(planes[next]), blend);
        if (!emission_only && has_aux)
            result.auxiliary = lerp(result.auxiliary, unpack(planes[next + area]), blend);
    }
    result.emission_max = (features & MASK_EMISSION) != 0 ? float(preset[3]) / 255. : 0.;
    result.emission_mean = result.emission_max == 0. ? 0. : asfloat(preset[6 + coverage]);
    result.has_normal = !emission_only && (features & NORMAL) != 0 && preset[5] != 0;
    result.valid = true;
    return result;
}
} // namespace mers
