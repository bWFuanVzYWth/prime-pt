module emitter;

import color;
import pt;
import surface;
import materials;
import dielectric;
import mers;

namespace emitter {
public static const uint ATTRIBUTE_WORDS = 13;
public typealias MaterialSurface = Surface<true, ATTRIBUTE_WORDS>;

/// 固定矩形在建网时缓存静态预设地址，跨 sprite 的矩形继续逐纹素查目录。
public func hit_material(Face face, SurfaceSample hit, uint features) -> mers::Sample {
    if (face.fixedRect &&
        (features & (mers::STATIC_GEOMETRY | mers::PRESET)) ==
            (mers::STATIC_GEOMETRY | mers::PRESET) &&
        (features &
         (mers::FALLBACK | mers::AUX | mers::ANIMATED | mers::SCALED | mers::MASK_EMISSION)) == 0) {
        let field = face.words + 1 + (6 + ATTRIBUTE_WORDS) * face.count + 2 * face.quad;
        let plane = loadAligned<4>((uint2 *)field);
        if (plane.y != 0)
            return mers::direct_sample(
                params.materials[plane.x + uint(hit.pixel.y) * plane.y + uint(hit.pixel.x)]);
    }
    return material_texel(hit, face.flags, features);
}

func attributes(face : Face) -> uint * {
    let count = face.count;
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

public func shading_normal(Face face, uint primitive, float2 bary, float3 normal, float3 view,
                           float2 encoded, SurfaceSample hit) -> float3 {
    float2 ab, ac;
    MaterialSurface.normal_uv_edges(face, primitive, bary, hit, ab, ac);
    let det = ab.x * ac.y - ab.y * ac.x;
    if (det == 0.)
        return normal;
    let p = attributes(face);
    let middle = 3 * (1 + (primitive & 1));
    let transform = (float3x3)ObjectToWorld3x4();
    let b = mul(transform, vertex(p + middle) - vertex(p));
    let c = mul(transform, vertex(p + middle + 3) - vertex(p));
    let u = (b * ac.y - c * ab.y) * sign(det);
    let v = (c * ab.x - b * ac.x) * sign(det);
    let t = normalize(u - normal * dot(u, normal));
    let bitangent = cross(normal, t) * sign(dot(cross(normal, t), v));
    let xy = (encoded * 255. - 128.) / 127.;
    let n = normalize(t * xy.x + bitangent * xy.y + normal * sqrt(saturate(1. - dot(xy, xy))));
    return dot(n, view) > 0. ? n : normal;
}
public func strength(face : Face, instance : uint, overlay_level : uint,
                     bool static_geometry = false) -> float {
    let level = (float(overlay_level) - 1.) / 15.;
    let gain = overlay_level == 0 ? asfloat(attributes(face)[12]) : level * level;
    return static_geometry ? gain : max(gain, instance_emission_gain(instance));
}
public func gain(face : Face, instance : uint, sampled : SurfaceSample, preset : mers::Sample,
                 uint features = mers::ALL) -> float {
    let native = (features & mers::NATIVE_EMISSION) != 0
                     ? strength(face, instance, sampled.overlay_level,
                                (features & mers::STATIC_GEOMETRY) != 0)
                     : 0.;
    if ((features & mers::MASK_EMISSION) == 0 || preset.emission_max <= 0.)
        return native;
    return preset.channels.y *
           (preset.emission_mean > 0. ? max(1., native / preset.emission_mean) : 1.);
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
    let opacity = (face.flags & (CUTOUT | TRANSLUCENT)) == CUTOUT && texel.a < CUTOUT_ALPHA
                      ? float(dielectric::entry_at(sampled) != 0)
                      : 1.;
    let preset = material_texel<true>(sampled, face.flags);
    return rec2020(texel.rgb) * (gain(face, instance, sampled, preset) * opacity);
}
} // namespace emitter
