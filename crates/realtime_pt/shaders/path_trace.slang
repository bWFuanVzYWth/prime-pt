import compact_lobes;
import contract_sample;
import mers;
import contract_surface;
import math_frame;
import opaque_evaluate;
import service_conversion;
import opaque_sample;
import opaque_state;
import service_sample;
import service_sanitization;
import materials;
import labpbr_surface;
import brdf;
import camera;
import color;
import emitter;
import lighting;
import material_trace;
import pt;
import sampling;
import surface;

[[vk::binding(1, 0)]] [[vk::image_format("rgba8")]]
RWTexture2D<float4> film;

[[vk::constant_id(3)]] const uint HIT_MATERIAL = mers::ALL;

func can_decode(uint capability) -> bool {
    return (HIT_MATERIAL & capability) != 0;
}

static const uint MAX_BOUNCES = 64;
static const uint ROULETTE_START = 5;
static const uint CAMERA_JITTER = 0, BSDF_UV = 2, ROULETTE = 3, BSDF_COMPONENT = 5;

enum PathStatus {
    Stop,
    Scatter,
    Miss
};

// 命中程序只解码本 SBT 记录需要的材质；所有记录在 raygen 共用灯光树与 BSDF 代码。
struct PathPayload {
    uint coverage_seed;
    PathStatus status;
    pt::SurfacePoint endpoint;
    float3 normal;
    float3 color;
    float roughness, ior, metalness, thin;
    float intensity, area;
    uint instance, quad;
};

struct Scatter {
    float3 throughput;
    float3 previous_point;
    float bsdf_over_local;
    float3 origin, outgoing;
    lighting::LightSample light;
    float3 shadow_origin, direct, emitted;

    [mutating] func shade(PathPayload hit, float3 view, sampling::CyclesPure sampler, uint bounce) {
        let endpoint = hit.endpoint;
        let geometric = dot(endpoint.normal, view) < 0. ? -endpoint.normal : endpoint.normal;
        let normal = hit.normal;
        let color = hit.color;
        let roughness = hit.roughness;
        let thin = hit.thin;
        let metalness = hit.metalness;
        let use_pbr = hit.ior > 0.;
        if (hit.intensity > 0.)
            emitted = throughput * color *
                      (hit.intensity * lighting::emission_weight(endpoint, hit.area, hit.quad,
                                                                 hit.instance, previous_point,
                                                                 bsdf_over_local));
        let keep_sampling = bounce + 1 < MAX_BOUNCES;
        let domain = bounce << 3;
        let local_p = lighting::local_probability(params.sun.y > 0. &&
                                                  (thin > 0. || dot(normal, params.sun) > 0.));
        // 先完成灯光树遍历，避免遍历期间保持整个 OpenPBR 闭包状态和局部坐标架。
        float3 wi = 0.;
        float density = 0.;
        if (!use_pbr || !(metalness == 1. && roughness * roughness < 1e-4)) {
            density = lighting::sample(endpoint, params.sun, local_p, sampler, domain, light, wi,
                                       shadow_origin);
        }
        let frame = openpbr::kernel::frame_from_normal(normal);
        let local_view = openpbr::kernel::to_local(frame, view);
        EnergyLut lut = {params.energy_lut};
        openpbr::kernel::OpaqueState state = {};
        if (use_pbr) {
            let material =
                labpbr::opaque_material(saturate(color), roughness, hit.ior, metalness, thin, true);
            state = openpbr::kernel::metallic_state(lut, material.base_roughness.xyz,
                                                    material.subsurface_albedo(), roughness,
                                                    hit.ior, thin, metalness, local_view);
        }
        if (density > 0. && (dot(normal, wi) * dot(geometric, wi) > 0.) &&
            (thin > 0. || dot(geometric, wi) > 0.)) {
            openpbr::kernel::SurfaceEvaluation e;
            if (use_pbr) {
                let evaluated = openpbr::kernel::opaque_evaluate(
                    local_view, openpbr::kernel::to_local(frame, wi), state);
                e = openpbr::kernel::sanitize_surface_evaluation(
                    {evaluated.response.value, evaluated.pdf}, evaluated.response.flags != 0);
            } else {
                e.pdf = brdf::lambertian_pdf(normal, wi);
                e.response = color * e.pdf;
            }
            let weight = keep_sampling && light.instance != lighting::SUN
                             ? lighting::power_weight(density, e.pdf)
                             : 1.;
            direct = throughput * e.response * (weight / density);
        }
        if (!any(direct > 0.))
            light.t_max = 0.;
        if (!keep_sampling)
            return;
        let uv = sampler.sample_2d(domain | BSDF_UV);
        float pdf;
        if (use_pbr) {
            let scatter = openpbr::kernel::sample_opaque_marginal(
                local_view, float3(uv, sampler.sample_1d(domain | BSDF_COMPONENT)), state);
            let events = openpbr::kernel::to_bsdf_event_flags(scatter.response.flags);
            outgoing = (events & openpbr::DISCRETE) != 0
                           ? normalize(reflect(-view, normal))
                           : openpbr::kernel::to_world(frame, scatter.wo);
            let checked = openpbr::kernel::sanitize_surface_sample<true>(
                {outgoing, scatter.response.value, scatter.pdf, 1., events});
            if (checked.event_flags == 0 ||
                !openpbr::kernel::geometric_event_support(geometric, view, outgoing, events)) {
                throughput = 0.;
                return;
            }
            throughput *= checked.response / checked.pdf;
            pdf = (events & openpbr::DISCRETE) == 0 ? scatter.pdf : 0.;
        } else {
            outgoing = brdf::lambertian_sample(normal, uv);
            throughput *= color;
            pdf = brdf::lambertian_pdf(normal, outgoing);
        }
        origin = pt::offset_origin(endpoint, outgoing);
        previous_point = endpoint.position;
        bsdf_over_local = local_p > 0. ? pdf / local_p : 0.;
    }
};

[shader("miss")] func miss_main(inout hit : PathPayload) { hit.status = PathStatus.Miss; }

    [shader("closesthit")] func
    closest_hit_main(inout hit : PathPayload, attr : BuiltInTriangleIntersectionAttributes) {
    let instance = InstanceID();
    let primitive = PrimitiveIndex();
    let face = load_hit_face(instance, primitive, can_decode(mers::STATIC_GEOMETRY));
    let texel = emitter::MaterialSurface.decode(face, instance, primitive, attr.barycentrics);
    hit.status = PathStatus.Scatter;
    hit.endpoint = emitter::surface_point(face, primitive, attr.barycentrics);
    let view = -WorldRayDirection();
    let geometric =
        dot(hit.endpoint.normal, view) < 0. ? -hit.endpoint.normal : hit.endpoint.normal;
    hit.color = emitter::rec2020(texel.texel.rgb);
    let preset = emitter::hit_material(face, texel, HIT_MATERIAL);
    let use_pbr = can_decode(mers::PRESET) && (!can_decode(mers::FALLBACK) || preset.valid);
    hit.ior = use_pbr ? 1. + 1.5 * preset.auxiliary.w : 0.;
    hit.metalness = preset.channels.x;
    let r2 = preset.channels.z * preset.channels.z;
    let d2 = preset.auxiliary.z * preset.auxiliary.z;
    hit.roughness =
        can_decode(mers::AUX) ? sqrt(sqrt(saturate(r2 * r2 + d2 * d2))) : preset.channels.z;
    hit.thin = can_decode(mers::SUBSURFACE) &&
                       (can_decode(mers::STATIC_GEOMETRY) || (face.flags >> 29) == 7)
                   ? preset.channels.w
                   : 0.;
    hit.normal = can_decode(mers::NORMAL) && preset.has_normal
                     ? emitter::shading_normal(face, primitive, attr.barycentrics, geometric, view,
                                               preset.auxiliary.xy, texel)
                     : geometric;
    hit.intensity = emitter::gain(face, instance, texel, preset, HIT_MATERIAL);
    if (hit.intensity > 0.) {
        hit.area = emitter::area_at_hit(face);
        hit.instance = instance;
        hit.quad = face.first_quad + face.quad;
    }
}

// 图元和射线共同确定覆盖率样本，阴影使用独立的种子。
[shader("anyhit")] func any_hit_main(inout hit : PathPayload,
                                     attr : BuiltInTriangleIntersectionAttributes) {
    let instance = InstanceID();
    let primitive = PrimitiveIndex();
    let face = load_coverage_face(instance, primitive);
    let candidate = classify_candidate(face.flags, CUTOUT | TRANSLUCENT);
    if (candidate != Candidate.SampleAlpha) {
        if (candidate == Candidate.Reject)
            IgnoreHit();
        return;
    }
    if ((face.flags & CUTOUT) != 0) {
        if (!cutout_covered<emitter::ATTRIBUTE_WORDS>(face, instance, primitive, attr.barycentrics))
            IgnoreHit();
        return;
    }
    let bits =
        sampling::pcg4d(uint4(hit.coverage_seed, instance, 2 * face.first_quad + primitive, 0)).x;
    let u = float(bits >> 8) * (1. / 16777216.);
    if (face.fixedRect) {
        let lo = face.alpha_bounds & 255u;
        let hi = 255u - (face.alpha_bounds >> 8);
        if (u < (float(lo) - 1.) / 255.)
            return;
        if (u >= (float(hi) + 1.) / 255.) {
            IgnoreHit();
            return;
        }
        if (!stochastic_alpha(face, primitive, attr.barycentrics, u))
            IgnoreHit();
    } else if (u >= emitter::MaterialSurface.decode(face, instance, primitive, attr.barycentrics)
                        .texel.a)
        IgnoreHit();
}

func visible_light(float3 origin, lighting::LightSample light, uint seed) -> float3 {
    if (light.t_max == 0.)
        return 0.;
    var shadow : PathPayload = {seed};
    RayDesc ray = {origin, 0., light.direction, light.t_max};
    TraceRay(scene,
             SURFACE_RAY_FLAGS | RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH |
                 RAY_FLAG_SKIP_CLOSEST_HIT_SHADER,
             0xff, 0, 1, 0, ray, shadow);
    return shadow.status == PathStatus.Miss ? light.radiance() : float3(0.);
}

func trace_path(uint2 pixel) -> float3 {
    let sampler = sampling::CyclesPure(pixel, params.frame, 0xc6c9dc26u, 1);
    var ray = camera_ray(params.camera, sampler.sample_2d(CAMERA_JITTER));
    let coverage = sampling::pcg4d(uint4(pixel, params.frame, 0)).x;
    var throughput = float3(1.);
    var previous_point = float3(0.);
    var previous_bsdf_over_local = 0.;
    var radiance = float3(0.);
    for (uint bounce = 0; bounce < MAX_BOUNCES; ++bounce) {
        let seed = coverage + 2 * bounce;
        var surface_hit : PathPayload = {seed};
        trace_material(ray, surface_hit);
        if (surface_hit.status == PathStatus.Miss) {
            radiance += throughput * lighting::sky_radiance(ray.Direction, params.sun.y);
            break;
        }
        if (surface_hit.status == PathStatus.Stop)
            break;
        var hit : Scatter = {throughput, previous_point, previous_bsdf_over_local};
        hit.shade(surface_hit, -ray.Direction, sampler, bounce);
        let visibility = visible_light(hit.shadow_origin, hit.light, seed + 1);
        throughput = hit.throughput;
        radiance += hit.emitted + hit.direct * visibility;
        let depth = bounce + 1;
        if (depth == MAX_BOUNCES || !any(throughput > 0.))
            break;
        let domain = bounce << 3;
        if (depth >= ROULETTE_START) {
            let survival = pt::rouletteProbability(throughput);
            if (sampler.sample_1d(domain | ROULETTE) >= survival)
                break;
            throughput /= survival;
        }
        previous_point = hit.previous_point;
        ray.Origin = hit.origin;
        ray.TMin = 0.;
        ray.Direction = hit.outgoing;
        previous_bsdf_over_local = hit.bsdf_over_local;
    }
    return radiance;
}

[shader("raygeneration")] func raygen_main() {
    let pixel = DispatchRaysIndex().xy;
    let radiance = color::LinearBt2020(trace_path(pixel));
    let srgb = radiance.to_linear_bt709().to_bt709().value();
    film[uint2(pixel.x, DispatchRaysDimensions().y - 1 - pixel.y)] = float4(srgb, 1.);
}
