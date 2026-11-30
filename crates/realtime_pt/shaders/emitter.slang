module emitter;

import color;
import pt;
import surface;

namespace emitter {
public static const uint ATTRIBUTE_WORDS = 13;
public typealias MaterialSurface = Surface<true, ATTRIBUTE_WORDS>;

func attributes(face : Face) -> uint * {
    let count = face.words[0] & 0x7fffffffu;
    let base = face.fixedRect ? 1 + 6 * count : 1 + 9 * count;
    return face.words + base + ATTRIBUTE_WORDS * face.quad;
}
func vertex(p : uint *) -> float3 {
    return asfloat(uint3(p[0], p[1], p[2]));
}
public func surface_point(face : Face, primitive : uint, bary : float2) -> pt::SurfacePoint {
    let p = attributes(face);
    let middle = 3 * (1 + (primitive & 1));
    return pt::triangle_point(vertex(p), vertex(p + middle), vertex(p + middle + 3), bary,
                              ObjectToWorld3x4(), WorldToObject3x4());
}

public func strength(face : Face, instance : uint, overlay_level : uint) -> float {
    let level = (float(overlay_level) - 1.) / 15.;
    let gain = overlay_level == 0 ? asfloat(attributes(face)[12]) : level * level;
    return max(gain, instance_emission_gain(instance));
}
public func rec2020(float3 rgb) -> float3 {
    return color::LinearBt709(rgb).to_linear_bt2020().value();
}

// BSDF 路径命中时，以两个世界空间三角形的总面积恢复与直接采样相同的面积 PDF。
public func area_at_hit(face : Face) -> float {
    let p = attributes(face);
    let a = vertex(p);
    let transform = (float3x3)ObjectToWorld3x4();
    let b = mul(transform, vertex(p + 3) - a);
    let c = mul(transform, vertex(p + 6) - a);
    let d = mul(transform, vertex(p + 9) - a);
    return 0.5 * (length(cross(b, c)) + length(cross(c, d)));
}

// 被阴影挡住的样本无需解码发光纹素。面积样本包含整个 quad，因此在终点计入覆盖率。
public func radiance(instance : uint, primitive : uint, bary : float2) -> float3 {
    let face = load_face(instance, primitive);
    let sampled = MaterialSurface.sample_dynamic(face, instance, primitive, bary);
    let texel = sampled.texel;
    let opacity = (face.flags & CUTOUT) != 0        ? float(texel.a >= CUTOUT_ALPHA)
                  : (face.flags & TRANSLUCENT) != 0 ? texel.a
                                                    : 1.;
    return rec2020(texel.rgb) * (strength(face, instance, sampled.overlay_level) * opacity);
}
} // namespace emitter
