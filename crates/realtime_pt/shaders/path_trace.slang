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
import math;
import color;
import emitter;
import dielectric;
import lighting;
import material_trace;
import pt;
import sampling;
import surface;

#if ACCUMULATE
import offline_pt;
#endif
[[vk::binding(1, 0)]] [[vk::image_format("rgba32f")]]
RWTexture2D<float4> film;

[[vk::constant_id(3)]] const uint HIT_MATERIAL = mers::ALL;

func can_decode(uint capability) -> bool {
    return (HIT_MATERIAL & capability) != 0;
}

static const uint MAX_BOUNCES = 64;
static const uint ROULETTE_START = 2;
static const uint CAMERA_JITTER = 0, BSDF_UV = 2, ROULETTE = 3, BSDF_COMPONENT = 5;

enum PathStatus {
    Shadow,
    Scatter,
    Dielectric,
    Guide,
    Miss
};

struct MaterialHit {
    PathStatus status;
    pt::SurfacePoint endpoint;
    float3 normal_or_extinction;
    float3 color;
    float roughness, ior, metalness, thin;
    float intensity, area;
    uint instance, quad;
};

func path_sampler() -> sampling::CyclesPure {
#if ACCUMULATE
    return sampling::CyclesPure(DispatchRaysIndex().xy, params.frame, 0xc6c9dc26u ^ params.seed,
                                params.sample_group);
#else
    return sampling::CyclesPure(DispatchRaysIndex().xy, params.frame, 0xc6c9dc26u, 256);
#endif
}

func direct_response(float3 wi, float density, float3 normal, float3 geometric, float thin,
                     bool use_pbr, float3 color, openpbr::kernel::Frame frame, float3 local_view,
                     openpbr::kernel::OpaqueState state, bool keep_sampling) -> float3 {
    if (dot(normal, wi) * dot(geometric, wi) <= 0. || (thin <= 0. && dot(geometric, wi) <= 0.))
        return 0.;
    openpbr::kernel::SurfaceEvaluation e;
    if (use_pbr) {
        let evaluated = openpbr::kernel::opaque_evaluate(
            local_view, openpbr::kernel::to_local(frame, wi), state);
        e = openpbr::kernel::sanitize_surface_evaluation({evaluated.response.value, evaluated.pdf},
                                                         evaluated.response.flags != 0);
    } else {
        e.pdf = brdf::lambertian_pdf(normal, wi);
        e.response = color * e.pdf;
    }
    let weight = keep_sampling ? lighting::power_weight(density, e.pdf) : 1.;
    return e.response * (weight / density);
}

// 输入为上一跳吞吐、介质及 MIS 状态。命中返回下一跳和已加权的光照，raygen 只判阴影。
struct PathPayload {
    PathStatus status;
    uint bounce;
    float4 medium;
    float3 throughput;
    float3 previous_point;
    float bsdf_pdf;
    float3 origin, outgoing;
    lighting::ShadowSample local, solar;
    float3 emitted;
    uint2 guide_key;

    [mutating] func shade(MaterialHit hit, float3 view, sampling::CyclesPure sampler,
                          uint depth_index) {
        let endpoint = hit.endpoint;
        let geometric = dot(endpoint.normal, view) < 0. ? -endpoint.normal : endpoint.normal;
        let normal = hit.normal_or_extinction;
        let color = hit.color;
        let roughness = hit.roughness;
        let thin = hit.thin;
        let metalness = hit.metalness;
        let use_pbr = can_decode(mers::PRESET) && hit.ior > 0.;
        let keep_sampling = depth_index + 1 < MAX_BOUNCES;
        let domain = depth_index << 3;
        let continuous = !(use_pbr && metalness == 1. && roughness * roughness < 1e-4);
        // 先遍历光树并读取发光纹素，再建立两个直接光样本及下一跳共用的 BSDF。
        float3 wi = 0.;
        float density = 0.;
        if (continuous)
            density = lighting::sample_local(endpoint, sampler, domain, local, wi);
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
        if (density > 0.) {
            local.contribution *=
                throughput * direct_response(wi, density, normal, geometric, thin, use_pbr, color,
                                             frame, local_view, state, keep_sampling);
            if (any(medium.xyz > 0.))
                local.contribution *= exp(-medium.xyz * (local.limit * length(local.direction)));
        }
        if (continuous && any(params.air.disk.xyz > 0.) &&
            (thin > 0. || dot(normal, params.sun) >= -sqrt(2. * params.air.disk.w))) {
            let sun_wi = lighting::sun_direction(params.sun, sampler, domain);
            if (sun_wi.y > params.air.horizon) {
                solar.contribution =
                    throughput * params.air.disk.xyz *
                    direct_response(sun_wi, lighting::sun_pdf(), normal, geometric, thin, use_pbr,
                                    color, frame, local_view, state, keep_sampling);
                if (any(medium.xyz > 0.))
                    solar.contribution *= exp(-medium.xyz * lighting::FAR_DISTANCE);
                solar.origin = pt::offset_origin(endpoint, sun_wi);
                solar.direction = sun_wi;
                solar.limit = lighting::FAR_DISTANCE;
            }
        }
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
        bsdf_pdf = pdf;
    }
};

void decode_hit(out MaterialHit hit, BuiltInTriangleIntersectionAttributes attr,
                bool emission_mis) {
    hit = {};
    let instance = InstanceID();
    let primitive = PrimitiveIndex();
    let face = load_hit_face(instance, primitive, can_decode(mers::STATIC_GEOMETRY));
    let texel = emitter::MaterialSurface.decode(face, instance, primitive, attr.barycentrics);
    hit.status = PathStatus.Scatter;
    hit.endpoint = emitter::surface_point(face, primitive, attr.barycentrics);
    let view = -WorldRayDirection();
    let geometric =
        dot(hit.endpoint.normal, view) < 0. ? -hit.endpoint.normal : hit.endpoint.normal;
    let translucent = (face.flags & TRANSLUCENT) != 0;
    let entry = translucent || can_decode(mers::DIELECTRIC) ? dielectric::entry_at(texel) : 0;
    mers::Sample preset = {};
    if (translucent || entry != 0) {
        // 上游提供绕序向外的封闭实体。与旧版 SolidBoundary
        // 一致，正面透射进入材质，背面透射进入空气。
#if OPTICAL_GUIDES
        hit.status = PathStatus.Dielectric;
        hit.ior = dot(hit.endpoint.normal, view) > 0. ? ((entry >> 31) != 0 ? 1.333 : 1.5) : 1.;
        return;
#else
        let transmitted = dot(hit.endpoint.normal, view) > 0. ? dielectric::interior(texel, entry)
                                                              : dielectric::AIR;
        hit.status = PathStatus.Dielectric;
        hit.ior = transmitted.w;
        hit.normal_or_extinction = transmitted.xyz;
        if (can_decode(mers::MASK_EMISSION))
            preset = material_texel<true>(texel, face.flags, HIT_MATERIAL);
#endif
    } else {
        preset = emitter::hit_material(face, texel, HIT_MATERIAL);
    }
#if !OPTICAL_GUIDES
    hit.intensity = emitter::gain(face, instance, texel, preset, HIT_MATERIAL);
    if (emission_mis && hit.intensity > 0.) {
        hit.area = emitter::inverse_area_pdf(face, instance, primitive, attr.barycentrics);
        hit.instance = instance;
        hit.quad = face.first_quad + face.quad;
    }
#endif
    if (hit.status == PathStatus.Scatter || hit.intensity > 0.)
        hit.color = emitter::rec2020(texel.texel.rgb);
    if (hit.status == PathStatus.Dielectric)
        return;
    let use_pbr = can_decode(mers::PRESET) && (!can_decode(mers::FALLBACK) || preset.valid);
    hit.ior = use_pbr ? 1. + 1.5 * preset.auxiliary.w : 0.;
    hit.metalness = can_decode(mers::METALLIC) ? preset.channels.x : 0.;
    let r2 = preset.channels.z * preset.channels.z;
    let d2 = preset.auxiliary.z * preset.auxiliary.z;
    hit.roughness =
        can_decode(mers::AUX) ? sqrt(sqrt(saturate(r2 * r2 + d2 * d2))) : preset.channels.z;
    hit.thin = can_decode(mers::SUBSURFACE) &&
                       (can_decode(mers::STATIC_GEOMETRY) || (face.flags >> 29) == 7)
                   ? preset.channels.w
                   : 0.;
    hit.normal_or_extinction =
        can_decode(mers::NORMAL) && preset.has_normal
            ? emitter::shading_normal(face, primitive, attr.barycentrics, geometric, view,
                                      preset.auxiliary.xy, texel)
            : geometric;
}

#if OPTICAL_GUIDES
[shader("closesthit")] void closest_hit_main(inout MaterialHit hit,
                                             BuiltInTriangleIntersectionAttributes attr) {
    decode_hit(hit, attr, false);
}

    [shader("miss")] void miss_main(inout MaterialHit hit) {
    hit.status = PathStatus.Miss;
}
#else
[shader("miss")] void miss_main(inout PathPayload path) {
    if (path.status == PathStatus.Scatter) {
        let dir = WorldRayDirection();
        float3 sky = params.air.background(dir, params.sun);
        // 小角度用弦长判盘边，避免单位向量点积在 1 附近的舍入扩大太阳盘。
        let chord = dir - params.sun;
        if (dir.y > params.air.horizon && dot(chord, chord) <= 2. * params.air.disk.w)
            sky += params.air.disk.xyz *
                   (path.bsdf_pdf > 0. ? lighting::power_weight(path.bsdf_pdf, lighting::sun_pdf())
                                       : 1.);
        path.emitted = path.throughput * sky;
        if (any(path.medium.xyz > 0.))
            path.emitted *= exp(-path.medium.xyz * RayTCurrent());
    }
    path.status = PathStatus.Miss;
}

    [shader("closesthit")] void closest_hit_main(inout PathPayload path,
                                                 BuiltInTriangleIntersectionAttributes attr) {
#if ACCUMULATE
    if (path.status == PathStatus.Guide) {
        let face = load_hit_face(InstanceID(), PrimitiveIndex(), can_decode(mers::STATIC_GEOMETRY));
        path.origin = WorldRayOrigin() + RayTCurrent() * WorldRayDirection();
        path.guide_key = uint2(InstanceID(), face.first_quad + face.quad);
        return;
    }
#endif
    MaterialHit hit;
    decode_hit(hit, attr, path.bsdf_pdf > 0.);
    let sampler = path_sampler();
    let dir = WorldRayDirection();
    if (any(path.medium.xyz > 0.))
        path.throughput *= exp(-path.medium.xyz * RayTCurrent());
    path.emitted = 0.;
    path.local.contribution = 0.;
    path.solar.contribution = 0.;
    if (hit.intensity > 0.)
        path.emitted = path.throughput * hit.color * hit.intensity *
                       lighting::emission_weight(hit.endpoint, hit.area, hit.quad, hit.instance,
                                                 path.previous_point, path.bsdf_pdf);
    if (hit.status == PathStatus.Dielectric) {
        let n = dot(dir, hit.endpoint.normal) < 0. ? hit.endpoint.normal : -hit.endpoint.normal;
        float3 weight;
        if (dielectric::scatter(dir, n, hit.ior / path.medium.w,
                                sampler.sample_1d((path.bounce << 3) | BSDF_COMPONENT),
                                path.outgoing, weight))
            path.medium = float4(hit.normal_or_extinction, hit.ior);
        path.throughput *= weight;
        path.origin = pt::offset_origin(hit.endpoint, path.outgoing);
        path.bsdf_pdf = 0.;
    } else {
        path.shade(hit, -dir, sampler, path.bounce);
    }
}
#endif

// 介质边界两面都参与追踪；叶片等遮罩保持逐纹素裁切。
[shader("anyhit")] func any_hit_main(inout hit : PathPayload,
                                     attr : BuiltInTriangleIntersectionAttributes) {
    let instance = InstanceID();
    let primitive = PrimitiveIndex();
    let face = load_coverage_face(instance, primitive);
    if ((face.flags & TRANSLUCENT) != 0)
        return;
    let candidate = classify_candidate(face.flags, CUTOUT);
    if (candidate == Candidate.Accept)
        return;
    if (face.check_dielectric && params.has_materials != 0) {
        // alpha、图集来源和像素坐标共享一次 UV 解码。覆盖标志中的 RGB 不参与这三项。
        let sample = Surface<false, emitter::ATTRIBUTE_WORDS>.decode(face, instance, primitive,
                                                                     attr.barycentrics);
        if ((candidate == Candidate.SampleAlpha && sample.texel.a >= CUTOUT_ALPHA) ||
            dielectric::entry_at(sample) != 0)
            return;
    } else if (candidate == Candidate.SampleAlpha &&
               cutout_covered<emitter::ATTRIBUTE_WORDS>(face, instance, primitive,
                                                        attr.barycentrics)) {
        return;
    }
    IgnoreHit();
}

#if !OPTICAL_GUIDES
func visible_light(lighting::ShadowSample light) -> float3 {
    if (!any(light.contribution > 0.))
        return 0.;
    var shadow : PathPayload = {PathStatus.Shadow};
    RayDesc ray = {light.origin, 0., light.direction, light.limit};
    TraceRay(scene,
             SURFACE_RAY_FLAGS | RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH |
                 RAY_FLAG_SKIP_CLOSEST_HIT_SHADER,
             0xff, 0, 1, 0, ray, shadow);
    return shadow.status == PathStatus.Miss ? light.contribution : float3(0.);
}

func trace_path() -> float3 {
    let sampler = path_sampler();
#if RR_COLOR
    var ray = camera_ray(params.camera, 0.5 + params.rr_jitter);
#else
    var ray = camera_ray(params.camera, sampler.sample_2d(CAMERA_JITTER));
#endif
    var path : PathPayload = {PathStatus.Scatter};
    path.throughput = 1.;
    path.medium = params.camera.origin.w != 0. ? dielectric::water() : dielectric::AIR;
    let initial_ior = path.medium.w;
    var radiance = float3(0.);
    for (uint bounce = 0; bounce < MAX_BOUNCES; ++bounce) {
        path.bounce = bounce;
        trace_material(ray, path);
        radiance += path.emitted;
        if (path.status == PathStatus.Miss)
            break;
        radiance += visible_light(path.local);
        radiance += visible_light(path.solar);
        if (bounce + 1 == MAX_BOUNCES || !any(path.throughput > 0.))
            break;
#if ACCUMULATE
        let start = params.roulette_start;
#else
        let start = ROULETTE_START;
#endif
        if (bounce + 1 >= start) {
            let eta = path.medium.w / initial_ior;
            let survival = pt::rouletteProbability(path.throughput * (eta * eta));
            if (sampler.sample_1d((bounce << 3) | ROULETTE) >= survival)
                break;
            path.throughput /= survival;
        }
        ray.Origin = path.origin;
        ray.Direction = path.outgoing;
        ray.TMin = 0.;
    }
    return radiance;
}
#endif

#if ACCUMULATE
// 历史记录由两个 uint4 构成，第一项保存线性 RGB 均值和累计权重，第二项标识静态曲面。
func reproject(uint2 pixel, uint2 size, float3 sample_value) -> float4 {
    // 稳定的中心可见性独立于颜色射线的亚像素抖动，避免轮廓的历史只累积单侧材质。
    let ray = camera_ray(params.camera);
    var guide : PathPayload = {PathStatus.Guide};
    trace_material(ray, guide);
    let sky = guide.status == PathStatus.Miss;
    let key = sky ? uint2(0xffffffffu, 0) : guide.guide_key;
    let camera = params.previous_camera;
    let delta = sky ? ray.Direction : guide.origin - camera.origin.xyz;
    let z = dot(delta, camera.forward.xyz);
    float4 sum = float4(sample_value, 1.);
    if (params.history_frames != 0 && z > 0.) {
        let ndc = float2(dot(delta, camera.right.xyz) / dot(camera.right.xyz, camera.right.xyz),
                         -dot(delta, camera.up.xyz) / dot(camera.up.xyz, camera.up.xyz)) /
                  z;
        let coord =
            params.same_camera != 0 ? float2(pixel) : (0.5 * ndc + 0.5) * float2(size) - 0.5;
        if (all(coord > -1.) && all(coord < float2(size))) {
            let base = int2(floor(coord));
            let f = frac(coord);
            [unroll] for (int y = 0; y < 2; ++y) {
                [unroll] for (int x = 0; x < 2; ++x) {
                    let q = base + int2(x, y);
                    if (any(q < 0) || any(q >= int2(size)))
                        continue;
                    let i = 2u * (uint(q.y) * size.x + uint(q.x));
                    if (any(params.history_read[i + 1].xy != key))
                        continue;
                    let h = asfloat(params.history_read[i]);
                    let weight = (x == 0 ? 1. - f.x : f.x) * (y == 0 ? 1. - f.y : f.y) * h.w;
                    sum += float4(h.xyz, 1.) * weight;
                }
            }
        }
    }
    let result = float4(sum.xyz / sum.w, sum.w);
    let i = 2u * (pixel.y * size.x + pixel.x);
    params.history_write[i] = asuint(result);
    params.history_write[i + 1] = uint4(key, 0, 0);
    return result;
}
#endif

#if RR_COLOR
[[vk::binding(11, 0)]] [[vk::image_format("rgba16f")]] RWTexture2D<float4> rr_noisy;
#endif

#if OPTICAL_GUIDES
#include "rr_guides.slang"
#else
    [shader("raygeneration")] func raygen_main() {
    let pixel = DispatchRaysIndex().xy;
    let radiance = color::LinearBt2020(trace_path());
    let target = uint2(pixel.x, DispatchRaysDimensions().y - 1 - pixel.y);
    let linear = radiance.to_linear_bt709();
#if RR_COLOR
    let v = select(isfinite(linear.value()), clamp(linear.value(), 0., 65504.), float3(0.));
    rr_noisy[pixel] = float4(v, 1.);
#elif ACCUMULATE
    if (params.use_history != 0)
        film[target] = reproject(pixel, DispatchRaysDimensions().xy, linear.value());
    else
        offline_pt::accumulate(film, target, uint2(params.history_frames, 0), linear.value());
#else
    film[target] = float4(linear.value(), 1.);
#endif
}
#endif
