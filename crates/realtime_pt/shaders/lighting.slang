module lighting;

import brdf;
import emitter;
import light_tree;
import math;
import pt;
import sampling;
import surface;

namespace lighting {
static const float FAR_DISTANCE = 1e6;
static const uint SUN = 0xffffffffu;
static const uint LIGHT_SELECT = 1, LIGHT_AREA = 4;

// 太阳存单位方向；面光源存错开两端点后的连接线。t_max 为零表示无需发射阴影。
public struct LightSample {
    public float3 direction;
    public float t_max;
    public uint instance, primitive;
    public float2 bary;

    public func radiance() -> float3 {
        return instance == SUN ? float3(math::PI) : emitter::radiance(instance, primitive, bary);
    }
};

public func sky_radiance(float3 direction, float sun_height) -> float3 {
    return direction.y > 0. ? float3(0.12 * saturate(sun_height * 8.)) : float3(0.);
}

public func local_probability(bool sun_visible) -> float {
    return light_tree::has_lights() ? (sun_visible ? 0.5 : 1.) : 0.;
}

// 两个策略各取一个样本的 power heuristic。先缩放，以免远处或近掠射角 PDF 溢出。
func power_weight(float pdf, float other) -> float {
    if (pdf >= other) {
        let ratio = other / pdf;
        return rcp(1. + ratio * ratio);
    }
    let ratio = pdf / other;
    return ratio * ratio / (1. + ratio * ratio);
}

public func emission_weight(pt::SurfacePoint hit, Face face, uint instance, float3 previous,
                            float bsdf_over_local) -> float {
    if (bsdf_over_local <= 0.)
        return 1.;
    let choice = light_tree::light_pmf(previous, instance, face.quad);
    if (choice <= 0.)
        return 1.;
    let delta = previous - hit.position;
    let r2 = dot(delta, delta);
    if (r2 <= 0.)
        return 1.;
    let cosine = abs(dot(hit.normal, delta * rsqrt(r2)));
    let area = emitter::area_at_hit(face);
    return power_weight(bsdf_over_local * cosine * area, choice * r2);
}

public func sample(pt::SurfacePoint from, float3 normal, float3 sun, float local_p,
                   sampling::CyclesPure rng, uint domain, bool sample_bsdf, out LightSample light)
    -> float {
    light = {};
    let u = rng.sample_1d(domain | LIGHT_SELECT);
    if (u >= local_p) {
        let cosine = dot(normal, sun);
        if (sun.y <= 0. || cosine <= 0.)
            return 0.;
        light = {sun, FAR_DISTANCE, SUN};
        return cosine / (1. - local_p);
    }
    let selected = light_tree::select_light(from.position, u / local_p);
    if (selected.pmf <= 0.)
        return 0.;
    // 两个三角形按面积分配区间，再用重心坐标均匀采样所选三角形。
    let area0 = length(cross(selected.b - selected.a, selected.c - selected.a));
    let area1 = length(cross(selected.c - selected.a, selected.d - selected.a));
    let twice_area = area0 + area1;
    let uv = rng.sample_2d(domain | LIGHT_AREA);
    let split = uv.x * twice_area;
    let first = split < area0;
    let triangle_area = first ? area0 : area1;
    if (triangle_area <= 0.)
        return 0.;
    let radius = sqrt(saturate((first ? split : split - area0) / triangle_area));
    let bary = radius * float2(1. - uv.y, uv.y);
    let target = pt::triangle_endpoint(selected.a, first ? selected.b : selected.c,
                                       first ? selected.c : selected.d, bary);
    let delta = target.position - from.position;
    let r2 = dot(delta, delta);
    if (r2 <= 0.)
        return 0.;
    let wi = delta * rsqrt(r2);
    let cosine = dot(normal, wi);
    let primitive = 2 * selected.quad + uint(!first);
    let facing = selected.winding * dot(target.normal, -wi);
    let projected =
        ((selected.userData & SINGLE_SIDED) != 0 ? facing : abs(facing)) * (0.5 * twice_area);
    if (cosine <= 0. || projected <= 0.)
        return 0.;
    let shadow = pt::connection_ray(from, target);
    if (!shadow.hasValue)
        return 0.;
    let ray = shadow.value;
    light = {ray.direction, ray.t_max, selected.instance, primitive, bary};
    let density = (local_p * selected.pmf) * r2;
    let weight = sample_bsdf ? power_weight(density, brdf::lambertian_pdf(cosine) * projected) : 1.;
    return cosine * projected * weight / density;
}
} // namespace lighting
