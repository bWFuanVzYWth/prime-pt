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
import atmosphere_sampling;
import earth;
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
    Stop,
    Scatter,
    Dielectric,
    Guide,
    Miss
};

// 命中程序只解码本 SBT 记录需要的材质；所有记录在 raygen 共用灯光树与 BSDF 代码。
struct PathPayload {
    PathStatus status;
    pt::SurfacePoint endpoint;
    // Scatter 保存着色法线，Dielectric 在同一载荷槽保存透射侧的消光系数。
    float3 normal_or_extinction;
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
    bool delta;
    lighting::LightSample light;
    float3 shadow_origin, direct, emitted;

    [mutating] func shade(PathPayload hit, float3 view, lighting::PathSampler sampler,
                          uint bounce) {
        let endpoint = hit.endpoint;
        let geometric = dot(endpoint.normal, view) < 0. ? -endpoint.normal : endpoint.normal;
        let normal = hit.normal_or_extinction;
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
        let sun_visible = params.sun.y > 0. && (thin > 0. || dot(normal, params.sun) > 0.);
        let local_p = lighting::local_probability(sun_visible);
        // 先完成灯光树遍历，避免遍历期间保持整个 OpenPBR 闭包状态和局部坐标架。
        float3 wi = 0.;
        float density = 0.;
        if ((sun_visible || local_p > 0.) &&
            !(use_pbr && metalness == 1. && roughness * roughness < 1e-4)) {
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
        delta = pdf == 0.;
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
    if (hit.status == PathStatus.Guide) {
        hit.endpoint.position = WorldRayOrigin() + RayTCurrent() * WorldRayDirection();
        hit.instance = instance;
        hit.quad = face.first_quad + face.quad;
        return;
    }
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
    if (hit.intensity > 0.) {
        hit.area = emitter::area_at_hit(face);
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
    hit.metalness = preset.channels.x;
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

func visible(float3 origin, float3 direction, float limit, float t_min) -> bool {
    var shadow : PathPayload = {};
    RayDesc ray = {origin, t_min, direction, limit};
    TraceRay(scene,
             SURFACE_RAY_FLAGS | RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH |
                 RAY_FLAG_SKIP_CLOSEST_HIT_SHADER,
             0xff, 0, 1, 0, ray, shadow);
    return shadow.status == PathStatus.Miss;
}

func direct_light(float3 origin, lighting::LightSample light, float3 direct, float4 medium)
    -> float3 {
    if (light.t_max == 0.)
        return 0.;
    if (!visible(origin, light.direction, light.t_max, 0.))
        return 0.;
    let contribution = direct * light.radiance();
    if (medium.w == 1. && light.instance != lighting::SUN && params.air.settings.w != 0.) {
        let distance_km = 0.001 * light.t_max * length(light.direction);
        return contribution * params.air.transmission(exp(-params.air.extinction * distance_km));
    }
    if (!any(medium.xyz > 0.))
        return contribution;
    return contribution * exp(-medium.xyz * (light.t_max * length(light.direction)));
}

func trace_path(uint2 pixel) -> float3 {
#if ACCUMULATE
    let sampler =
        lighting::PathSampler(pixel, params.frame, 0xc6c9dc26u ^ params.seed, params.sample_group);
    let start = params.roulette_start;
#else
    let sampler = sampling::CyclesPure(pixel, params.frame, 0xc6c9dc26u, 256);
    let start = ROULETTE_START;
#endif
    var ray = camera_ray(params.camera, params.rr_enabled != 0 ? 0.5 + params.rr_jitter
                                                               : sampler.sample_2d(CAMERA_JITTER));
    var throughput = float3(1.);
    var medium = params.camera.origin.w != 0. ? dielectric::water() : dielectric::AIR;
    bool see_disk = true;
    float eta_scale = 1.;
    var previous_point = float3(0.);
    var previous_bsdf_over_local = 0.;
    var radiance = float3(0.);
    for (uint bounce = 0; bounce < MAX_BOUNCES; ++bounce) {
        var surface_hit : PathPayload = {};
        trace_material(ray, surface_hit);
        let miss = surface_hit.status == PathStatus.Miss;
        let air = params.air;
        if (air.settings.w != 0. && medium.w == 1. && surface_hit.status != PathStatus.Stop) {
            // 天空表含整条晴空积分；未命中时只扣除近场被地形遮住的太阳散射。
            let metres = miss ? 2048. : length(surface_hit.endpoint.position - ray.Origin);
            let dt = metres * 0.001;

            let u = sampler.sample_1d((bounce << 3) | 6);
            let point = ray.Origin + ray.Direction * (u * metres);
            let weight = dt * exp(-air.extinction * (u * dt));
            float3 scattered = 0.;
            if (any(air.irradiance > 0.)) {
                let lit = visible(point, params.sun, lighting::FAR_DISTANCE, 0.001);
                if (lit != miss) {
                    let direct = max(air.rgb(air.source(dot(ray.Direction, params.sun)) *
                                             air.irradiance * weight),
                                     0.);
                    scattered = miss ? -direct : direct;
                }
            }
            if (miss) {
                let sky = air.background(ray.Direction, params.sun);
                let disk = see_disk && dot(ray.Direction, params.sun) >= air.settings.z
                               ? max(air.solar_rgb.xyz, 0.) * air.settings.w
                               : 0.;
                radiance += throughput * (max(sky + scattered, 0.) + disk);
                break;
            }
            // 天空多次散射照亮有限空气段。均匀立体角采样，几何可见性保留洞内遮挡。
            let uv = sampler.sample_2d((bounce << 3) | 7);
            let y = 2. * uv.x - 1.;
            let r = sqrt(max(1. - y * y, 0.));
            let wi = float3(r * cos(2. * math::PI * uv.y), y, r * sin(2. * math::PI * uv.y));
            if (air.settings.y > 0. && visible(point, wi, lighting::FAR_DISTANCE, 0.001)) {
                let response =
                    air.rgb(air.source(dot(ray.Direction, wi)) * weight * air.solar_spectrum) /
                    max(air.rgb(air.solar_spectrum), 1e-12);
                scattered += 4. * math::PI * max(response, 0.) * air.background(wi, params.sun);
            }
            radiance += throughput * scattered;
            throughput *=
                air.transmission(atmosphere::segment_transport(air.extinction, dt).transmittance);
        }
        if (miss) {
            if (any(medium.xyz > 0.))
                throughput *= exp(-medium.xyz * ray.TMax);
            let sky = air.settings.w == 0. ? lighting::sky_radiance(ray.Direction, params.sun.y)
                                           : air.background(ray.Direction, params.sun);
            radiance += throughput * sky;
            break;
        }
        if (surface_hit.status == PathStatus.Stop)
            break;
        if (any(medium.xyz > 0.))
            throughput *= exp(-medium.xyz * length(surface_hit.endpoint.position - ray.Origin));
        var hit : Scatter = {throughput, previous_point, previous_bsdf_over_local};
        if (surface_hit.status == PathStatus.Dielectric) {
            let geometric = surface_hit.endpoint.normal;
            let normal = dot(ray.Direction, geometric) < 0. ? geometric : -geometric;
            let target_medium = float4(surface_hit.normal_or_extinction, surface_hit.ior);
            let eta = target_medium.w / medium.w;
            float3 weight;
            let transmit = dielectric::scatter(ray.Direction, normal, eta,
                                               sampler.sample_1d((bounce << 3) | BSDF_COMPONENT),
                                               hit.outgoing, weight);
            if (surface_hit.intensity > 0.)
                radiance += throughput * surface_hit.color * surface_hit.intensity *
                            lighting::emission_weight(surface_hit.endpoint, surface_hit.area,
                                                      surface_hit.quad, surface_hit.instance,
                                                      previous_point, previous_bsdf_over_local);
            if (transmit) {
                medium = target_medium;
                eta_scale *= eta * eta;
            }
            throughput *= weight;
            hit.origin = pt::offset_origin(surface_hit.endpoint, hit.outgoing);
            hit.previous_point = surface_hit.endpoint.position;
            hit.bsdf_over_local = 0.;
            hit.delta = true;
        } else {
            hit.shade(surface_hit, -ray.Direction, sampler, bounce);
            throughput = hit.throughput;
            radiance +=
                hit.emitted + direct_light(hit.shadow_origin, hit.light, hit.direct, medium);
        }
        let depth = bounce + 1;
        if (depth == MAX_BOUNCES || !any(throughput > 0.))
            break;
        let domain = bounce << 3;
        if (depth >= start) {
            let survival = pt::rouletteProbability(throughput * eta_scale);
            if (sampler.sample_1d(domain | ROULETTE) >= survival)
                break;
            throughput /= survival;
        }
        see_disk = hit.delta;
        previous_point = hit.previous_point;
        ray.Origin = hit.origin;
        ray.TMin = 0.;
        ray.Direction = hit.outgoing;
        previous_bsdf_over_local = hit.bsdf_over_local;
    }
    return radiance;
}

#if ACCUMULATE
// 历史记录由两个 uint4 构成，第一项保存线性 RGB 均值和累计权重，第二项标识静态曲面。
func reproject(uint2 pixel, uint2 size, float3 sample_value) -> float4 {
    // 稳定的中心可见性独立于颜色射线的亚像素抖动，避免轮廓的历史只累积单侧材质。
    let ray = camera_ray(params.camera);
    var guide : PathPayload = {PathStatus.Guide};
    trace_material(ray, guide);
    let sky = guide.status == PathStatus.Miss;
    let key = sky ? uint2(0xffffffffu, 0) : uint2(guide.instance, guide.quad);
    let camera = params.previous_camera;
    let delta = sky ? ray.Direction : guide.endpoint.position - camera.origin.xyz;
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

#if OPTICAL_GUIDES
#include "rr_guides.slang"
#else
[shader("raygeneration")] func raygen_main() {
    let pixel = DispatchRaysIndex().xy;
    let radiance = color::LinearBt2020(trace_path(pixel));
    let target = uint2(pixel.x, DispatchRaysDimensions().y - 1 - pixel.y);
    let linear = radiance.to_linear_bt709();
    if (params.rr_enabled != 0) {
        let v = select(isfinite(linear.value()), clamp(linear.value(), 0., 65504.), float3(0.));
        let i = pixel.y * DispatchRaysDimensions().x + pixel.x;
        params.rr_planes[2 * i] = packHalf2x16(v.xy);
        params.rr_planes[2 * i + 1] = packHalf2x16(float2(v.z, 1.));
        return;
    }
#if ACCUMULATE
    if (params.use_history != 0)
        film[target] = reproject(pixel, DispatchRaysDimensions().xy, linear.value());
    else
        offline_pt::accumulate(film, target, uint2(params.history_frames, 0), linear.value());
#else
    film[target] = float4(linear.value(), 1.);
#endif
}
#endif
