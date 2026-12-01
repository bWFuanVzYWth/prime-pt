module lighting;

import brdf;
import emitter;
import light_tree;
import math;
import materials;
import pt;
import sampling;
import surface;

namespace lighting {
public static const float FAR_DISTANCE = 1e6;
#if ACCUMULATE
public struct PathSampler {
    public sampling::CyclesPure sobol;
    public sampling::Pcg4dSampler pcg;
    public bool independent;
    public __init(uint2 pixel, uint frame, uint seed, uint group) {
        independent = group == 0;
        if (independent) {
            pcg = sampling::pcg4d_sampler(pixel, uint2(frame, 0), seed);
        } else {
            sobol = sampling::CyclesPure(pixel, frame, seed, group);
        }
    }
    public func sample_1d(uint domain) -> float {
        if (independent)
            return pcg.sample_1d(domain & 7, domain >> 3);
        return sobol.sample_1d(domain);
    }
    public func sample_2d(uint domain) -> float2 {
        if (independent)
            return pcg.sample_2d(domain & 7, domain >> 3);
        return sobol.sample_2d(domain);
    }
};
#else
public typealias PathSampler = sampling::CyclesPure;
#endif
public static const uint SUN = 0xffffffffu;
static const uint LIGHT_SELECT = 1, LIGHT_AREA = 4;

// 太阳存单位方向；面光源存错开两端点后的连接线。t_max 为零表示无需发射阴影。
public struct LightSample {
    public float3 direction;
    public float t_max;
    public uint instance, primitive;
    public float2 bary;

    public func radiance() -> float3 {
        return instance == SUN ? (params.air.settings.w == 0. ? float3(math::PI)
                                                              : max(params.air.solar_rgb.xyz, 0.))
                               : emitter::radiance(instance, primitive, bary);
    }
};

public func sky_radiance(float3 direction, float sun_height) -> float3 {
    return direction.y > 0. ? float3(0.12 * saturate(sun_height * 8.)) : float3(0.);
}

public func local_probability(bool sun_visible) -> float {
    return light_tree::has_lights() ? (sun_visible ? 0.5 : 1.) : 0.;
}

// 两个策略各取一个样本的 power heuristic。先缩放，以免远处或近掠射角 PDF 溢出。
public func power_weight(float pdf, float other) -> float {
    if (pdf >= other) {
        let ratio = other / pdf;
        return rcp(1. + ratio * ratio);
    }
    let ratio = pdf / other;
    return ratio * ratio / (1. + ratio * ratio);
}

public func emission_weight(pt::SurfacePoint hit, float area, uint quad, uint instance,
                            float3 previous, float bsdf_over_local) -> float {
    if (bsdf_over_local <= 0.)
        return 1.;
    let choice = light_tree::light_pmf(previous, instance, quad);
    if (choice <= 0.)
        return 1.;
    let delta = previous - hit.position;
    let r2 = dot(delta, delta);
    if (r2 <= 0.)
        return 1.;
    let cosine = abs(dot(hit.normal, delta * rsqrt(r2)));
    return power_weight(bsdf_over_local * cosine * area, choice * r2);
}

public func sample(pt::SurfacePoint from, float3 sun, float local_p, PathSampler rng, uint domain,
                   out LightSample light, out float3 wi, out float3 origin) -> float {
    light = {};
    wi = 0.;
    origin = 0.;
    let u = local_p > 0. ? rng.sample_1d(domain | LIGHT_SELECT) : 0.;
    if (u >= local_p) {
        if (sun.y <= 0.)
            return 0.;
        light = {sun, FAR_DISTANCE, SUN};
        wi = sun;
        origin = pt::offset_origin(from, sun);
        return 1. - local_p;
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
    wi = delta * rsqrt(r2);
    let primitive = 2 * selected.quad + uint(!first);
    let facing = selected.winding * dot(target.normal, -wi);
    let projected =
        ((selected.userData & SINGLE_SIDED) != 0 ? facing : abs(facing)) * (0.5 * twice_area);
    if (projected <= 0.)
        return 0.;
    let shadow = pt::connection_ray(from, target);
    if (!shadow.hasValue)
        return 0.;
    let ray = shadow.value;
    light = {ray.direction, ray.t_max, selected.instance, primitive, bary};
    origin = ray.origin;
    return local_p * selected.pmf * r2 / projected;
}
} // namespace lighting
