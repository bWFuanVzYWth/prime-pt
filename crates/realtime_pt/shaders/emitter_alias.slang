module emitter_alias;
import materials;
import surface;

namespace emitter_alias {
float cross2(float2 a, float2 b) {
    return a.x * b.y - a.y * b.x;
}

// 正向选点与反向求密度共用坐标映射。密度相对于均匀单位方形，换算到面积时再除以三角形面积的两倍。
// 采到裁剪区域外会产生空样本。少量均匀分量为动画亮度变化、贴层和非仿射 UV 保留完整支持。
public func proposal<let draw : bool>(Face face, uint instance, inout float2 q, float2 choice,
                                      float2 jitter) -> float {
    UvSelection selected;
    return proposal<draw>(face, instance, q, choice, jitter, selected);
}
public func proposal<let draw : bool>(Face face, uint instance, inout float2 q, float2 choice,
                                      float2 jitter, out UvSelection selected) -> float {
    selected = {};
    if (params.alias_offset == 0 || world_feature(face))
        return 1.;
    let extent = light_extent(face);
    let cell = min(uint2(q * extent), extent - 1);
    var local = q * extent - float2(cell);
    var uv = light_uv<13, !draw>(face, instance, cell, selected);
    // 任意四角 UV 沿原映射的对角线分片。选中半区的概率也计入相对于整个方形的密度。
    let split = any(uv.warp != 0.);
    let side = uv.other_diagonal ? local.x + local.y > 1. : local.x >= local.y;
    if (split) {
        if (uv.other_diagonal && side) {
            uv.base -= uv.warp;
            uv.du += uv.warp;
            uv.dv += uv.warp;
        } else if (!uv.other_diagonal) {
            if (side)
                uv.dv += uv.warp;
            else
                uv.du += uv.warp;
        }
    }
    let det = cross2(uv.du, uv.dv);
    if (!(abs(det) > 1e-8))
        return 1.;
    uint *table = params.materials + params.alias_offset;
    uint offset;
    if (uv.source == 3) {
        let skin = bone_pixels(instance);
        table = skin + 2 + skin[0] * skin[1];
        offset = table[0];
    } else {
        let header = table + 5 * uv.source;
        if (header[0] == 0)
            return 1.;
        var centroid = float2(0.5);
        if (split)
            centroid = uv.other_diagonal ? float2(side ? 2. / 3. : 1. / 3.)
                                         : (side ? float2(2., 1.) : float2(1., 2.)) / 3.;
        let center = uv.base + centroid.x * uv.du + centroid.y * uv.dv;
        let tile = uint2(clamp(center, 0., float2(header[0] - 1, header[1] - 1))) >> header[2];
        offset = table[header[4] + tile.y * header[3] + tile.x];
    }
    if (offset == 0)
        return 1.;
    let desc = table + offset;
    let base = float2(desc[0], desc[1]);
    let size = uint2(desc[2], desc[3]);
    let n = size.x * size.y;
    let jacobian = (split ? 0.5 : 1.) * abs(det);
    let fraction = 0.96875 * saturate(jacobian / float(n));
    let entries = desc + 4;
    if (draw && choice.x < fraction) {
        let x = choice.y * float(n);
        let slot = min(uint(x), n - 1);
        let pixel = frac(x) < asfloat(entries[3 * slot]) ? slot : entries[3 * slot + 1];
        let target = base + float2(pixel % size.x, pixel / size.x) + jitter - uv.base;
        local = float2(cross2(target, uv.dv), cross2(uv.du, target)) / det;
        if (any(local < 0.) || any(local >= 1.))
            return 0.;
        if (split && (uv.other_diagonal ? local.x + local.y > 1. : local.x >= local.y) != side)
            return 0.;
        q = (float2(cell) + local) / float2(extent);
    }
    let pos = int2(floor(uv.base + local.x * uv.du + local.y * uv.dv - base));
    var density = 1. - fraction;
    if (all(pos >= 0) && all(uint2(pos) < size)) {
        let i = uint(pos.y) * size.x + uint(pos.x);
        density += fraction * jacobian * asfloat(entries[3 * i + 2]);
    }
    return density;
}

public func square(uint primitive, float2 bary) -> float2 {
    return (primitive & 1) == 0 ? float2(bary.x + bary.y, bary.y) : float2(bary.x, bary.x + bary.y);
}
} // namespace emitter_alias
