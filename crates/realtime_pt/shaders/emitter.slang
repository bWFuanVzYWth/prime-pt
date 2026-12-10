module emitter;

import color;
import emitter_alias;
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

/// 解码阶段的 9 个标量 / 36 B 临时量，供命中点、法线和面积 PDF 共用；不进入 payload。
public struct HitTriangle {
    public float3 a, b, c;
};
/// 同一命中只读取一次三角形属性。矩阵由 RT 内建量提供，不保存在此状态中。
public func load_hit_triangle(Face face, uint primitive) -> HitTriangle {
    let p = attributes(face);
    let middle = 3 * (1 + (primitive & 1));
    return {vertex(p), vertex(p + middle), vertex(p + middle + 3)};
}
/// 从已读取的三角形重建误差界与命中点。
public func surface_point(HitTriangle triangle, float2 bary) -> pt::SurfacePoint {
    return pt::triangle_point(triangle.a, triangle.b, triangle.c, bary, ObjectToWorld3x4(),
                              WorldToObject3x4());
}

/// UV 导数沿用可见叶，几何边向量复用已读取的顶点。
public func shading_normal(Face face, uint primitive, float2 bary, float3 normal, float3 view,
                           float2 encoded, SurfaceSample hit, HitTriangle triangle) -> float3 {
    float2 ab, ac;
    MaterialSurface.normal_uv_edges(face, primitive, bary, hit, ab, ac);
    let det = ab.x * ac.y - ab.y * ac.x;
    if (det == 0.)
        return normal;
    let transform = (float3x3)ObjectToWorld3x4();
    let b = mul(transform, triangle.b - triangle.a);
    let c = mul(transform, triangle.c - triangle.a);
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

// 对同一个面内概率取倒数，供 BSDF 命中时计算互补的 MIS 权重。

/// 复用已读取的顶点计算 BSDF 命中灯光的面积概率密度倒数。
public func inverse_area_pdf(Face face, uint instance, uint primitive, float2 bary,
                             HitTriangle triangle) -> float {
    let transform = (float3x3)ObjectToWorld3x4();
    let b = mul(transform, triangle.b - triangle.a);
    let c = mul(transform, triangle.c - triangle.a);
    var q = emitter_alias::square(primitive, bary);
    return length(cross(b, c)) / emitter_alias::proposal<false>(face, instance, q, 0., 0.);
}

// 面积样本包含整个 quad，因此在终点计入覆盖率。
public func radiance(Face face, uint instance, uint primitive, float2 bary) -> float3 {
    return radiance(face, instance, primitive, bary, {});
}
public func radiance(Face face, uint instance, uint primitive, float2 bary, UvSelection selected)
    -> float3 {
    let sampled = MaterialSurface.sample_dynamic(face, instance, primitive, bary, selected);
    let texel = sampled.texel;
    let opacity = (face.flags & (CUTOUT | TRANSLUCENT)) == CUTOUT && texel.a < CUTOUT_ALPHA
                      ? float(dielectric::entry_at(sampled) != 0)
                      : 1.;
    mers::Sample preset = {};
    if (!world_feature(face))
        preset = material_texel<true>(sampled, face.flags);
    return rec2020(texel.rgb) * (gain(face, instance, sampled, preset) * opacity);
}

public func surface_point(face : Face, primitive : uint, bary : float2) -> pt::SurfacePoint {
    return surface_point(load_hit_triangle(face, primitive), bary);
}

public func shading_normal(Face face, uint primitive, float2 bary, float3 normal, float3 view,
                           float2 encoded, SurfaceSample hit) -> float3 {
    return shading_normal(face, primitive, bary, normal, view, encoded, hit,
                          load_hit_triangle(face, primitive));
}

public func inverse_area_pdf(Face face, uint instance, uint primitive, float2 bary) -> float {
    return inverse_area_pdf(face, instance, primitive, bary, load_hit_triangle(face, primitive));
}
} // namespace emitter
