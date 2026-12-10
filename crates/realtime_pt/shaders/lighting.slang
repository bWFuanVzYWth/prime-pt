module lighting;

import brdf;
import emitter;
import emitter_alias;
import light_tree;
import math;
import materials;
import pt;
import sampling;
import surface;

namespace lighting {
[[vk::constant_id(0)]] const uint MIS_BALANCE = 0;
public static const float FAR_DISTANCE = 1e6;
static const uint LIGHT_SELECT = 1, LIGHT_AREA = 4, SUN_AREA = 6;

public struct ShadowSample {
    public float3 origin, direction, contribution;
    public float limit;
};

public func sun_pdf() -> float {
    return rcp(2. * math::PI * params.air.disk);
}

// 两个策略各取一个样本。先缩放，以免远处或近掠射角 PDF 溢出。
public func mis_weight(float pdf, float other) -> float {
    if (pdf <= 0.)
        return 0.;
    if (pdf >= other) {
        let ratio = other / pdf;
        return rcp(1. + (MIS_BALANCE != 0 ? ratio : ratio * ratio));
    }
    let ratio = pdf / other;
    let relative = MIS_BALANCE != 0 ? ratio : ratio * ratio;
    return relative / (1. + relative);
}

public func emission_weight(pt::SurfacePoint hit, float area, uint quad, uint instance,
                            float3 previous, float bsdf_pdf) -> float {
    if (bsdf_pdf <= 0.)
        return 1.;
    let choice = light_tree::light_pmf(previous, instance, quad);
    if (choice <= 0.)
        return 1.;
    let delta = previous - hit.position;
    let r2 = dot(delta, delta);
    if (r2 <= 0.)
        return 1.;
    let cosine = abs(dot(hit.normal, delta * rsqrt(r2)));
    return mis_weight(bsdf_pdf * cosine * area, choice * r2);
}

public func sun_direction(float3 sun, sampling::CyclesPure rng, uint domain) -> float3 {
    let uv = rng.sample_2d(domain | SUN_AREA);
    let height = uv.x * params.air.disk;
    let radius = sqrt(height * (2. - height));
    let tangent = normalize(cross(abs(sun.y) < 0.9 ? float3(0., 1., 0.) : float3(1., 0., 0.), sun));
    let phi = 2. * math::PI * uv.y;
    return sun * (1. - height) + radius * (cos(phi) * tangent + sin(phi) * cross(sun, tangent));
}

public func sample_local(pt::SurfacePoint from, sampling::CyclesPure rng, uint domain,
                         out ShadowSample light, out float3 wi) -> float {
    light = {};
    wi = 0.;
    if (!light_tree::has_lights())
        return 0.;
    let selected = light_tree::select_light(from.position, rng.sample_1d(domain | LIGHT_SELECT));
    if (selected.pmf <= 0.)
        return 0.;
    // 单位方形的两个半区各映射到一个真实三角形。用该三角形的雅可比换算面积密度。
    var q = rng.sample_2d(domain | LIGHT_AREA);
    let face = load_face(selected.instance, 2 * selected.quad);
    UvSelection mapping;
    let density =
        emitter_alias::proposal<true>(face, selected.instance, q, rng.sample_2d(domain | 7),
                                      rng.sample_2d(0x80000000u | domain | LIGHT_AREA), mapping);
    if (density <= 0.)
        return 0.;
    let first = q.x >= q.y;
    let bary = first ? float2(q.x - q.y, q.y) : float2(q.x, q.y - q.x);
    let twice_area = length(cross((first ? selected.b : selected.c) - selected.a,
                                  (first ? selected.c : selected.d) - selected.a));
    let target = pt::triangle_endpoint(selected.a, first ? selected.b : selected.c,
                                       first ? selected.c : selected.d, bary);
    let delta = target.position - from.position;
    let r2 = dot(delta, delta);
    if (r2 <= 0.)
        return 0.;
    wi = delta * rsqrt(r2);
    let primitive = 2 * selected.quad + uint(!first);
    let facing = selected.winding * dot(target.normal, -wi);
    let projected = ((selected.userData & SINGLE_SIDED) != 0 ? facing : abs(facing)) * twice_area;
    if (projected <= 0.)
        return 0.;
    let shadow = pt::connection_ray(from, target);
    if (!shadow.hasValue)
        return 0.;
    let ray = shadow.value;
    light.origin = ray.origin;
    light.direction = ray.direction;
    light.limit = ray.t_max;
    light.contribution = emitter::radiance(face, selected.instance, primitive, bary, mapping);
    return selected.pmf * density * r2 / projected;
}
} // namespace lighting
