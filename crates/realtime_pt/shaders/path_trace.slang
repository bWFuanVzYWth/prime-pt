import mers_hwss;
import spectrum_packet;
#include "spectrum_config.slangh"
import hwss;
import compact_lobes;
import compact_opaque;
import contract_sample;
import mers;
import contract_surface;
import math_frame;
import opaque_evaluate;
import opaque_lobes;
import contract_flags;
import service_conversion;
import opaque_sample;
import opaque_state;
import service_sample;
import service_sanitization;
import materials;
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
[[vk::constant_id(1)]] const uint ROULETTE_LINEAR = 0;
// ID 按阶段独立。closest-hit 的 3 是材质掩码，raygen 的 3 是镜面链开关。
[[vk::constant_id(3)]] const uint SPECULAR_CHAIN = 0;

func can_decode(uint capability) -> bool {
    return (HIT_MATERIAL & capability) != 0;
}

// 必须保留的安全兜底；不能因光谱通道数或无偏积分要求移除。
static const uint MAX_BOUNCES = 64;
static const uint ROULETTE_START = 2;
static const uint CAMERA_JITTER = 0, BSDF_UV = 2, ROULETTE = 3, BSDF_COMPONENT = 5;

#include "environment_miss.slang"
#include "path_state.slang"
#include "stage_contracts.slang"
#ifndef PRIMARY_SPLIT_LANE
#define PRIMARY_SPLIT_LANE -1
#endif
#ifndef AB_VALIDATE
#define AB_VALIDATE 0
#endif
#ifndef OPTICAL_GUIDES
#define OPTICAL_GUIDES 0
#endif
#ifndef VIEW_FOG_PASS
#define VIEW_FOG_PASS 0
#endif
#if AB_VALIDATE
func ab_init() {
    film[DispatchRaysIndex().xy] = float4(0., 0., 2166136., 3747613.);
}
func ab_record(RayDesc ray, uint tag, float distance) {
    let pixel = DispatchRaysIndex().xy;
    uint4 state = uint4(film[pixel]);
    if (tag == 0)
        state.x += 1;
    else
        state.y += 1;
    uint2 h = state.zw;
    h = (h ^ asuint(ray.Origin.xy)) * uint2(16777619u, 2246822519u);
    h = (h ^ asuint(ray.Direction.xy)) * uint2(3266489917u, 668265263u);
    h = (h ^ asuint(float2(ray.Direction.z, distance))) * uint2(16777619u, 2246822519u);
    state.zw = h & 0xffffffu;
    film[pixel] = float4(state);
}
#endif

#include "view_fog_record.slang"
func query_light(SpectralShadow light, WavelengthSample sample, PathStatus source, float3 rgb)
    -> SpectralPacket {
    if (!any(light.contribution > 0.))
        return SpectralPacket(0.);
    let spectral = source != PathStatus.Shadow;
    var shadow : MaterialHit = {source};
    if (spectral)
        set_environment_query(shadow, sample);
    if (source == PathStatus.EmitterShadow)
        shadow.color = rgb;
    RayDesc ray = {light.origin, 0., light.direction, light.limit};
#if AB_VALIDATE
    ab_record(ray, 1u, ray.TMax);
#endif
    TraceRay(scene,
             SURFACE_RAY_FLAGS | RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH |
                 RAY_FLAG_SKIP_CLOSEST_HIT_SHADER,
             0xff, 0, 1, 0, ray, shadow);
    if (shadow.status != PathStatus.Miss)
        return SpectralPacket(0.);
    return spectral ? light.contribution * load_environment(shadow) : light.contribution;
}
func visible_light(SpectralShadow light, WavelengthSample sample = {}, bool solar = false)
    -> SpectralPacket {
    return query_light(light, sample, solar ? PathStatus.SolarShadow : PathStatus.Shadow,
                       float3(0.));
}
func visible_emitter(SpectralShadow light, WavelengthSample sample, float3 rgb) -> SpectralPacket {
    return query_light(light, sample, PathStatus.EmitterShadow, rgb);
}

#include "callable_stages.slang"
#include "path_stages.slang"
#include "solar_chain.slang"
#include "stage_dispatch.slang"

void decode_hit(out MaterialHit hit, BuiltInTriangleIntersectionAttributes attr,
                bool emission_mis) {
    hit = {};
    let instance = InstanceID();
    let primitive = PrimitiveIndex();
    let face = load_hit_face(instance, primitive, can_decode(mers::STATIC_GEOMETRY));
    let texel = emitter::MaterialSurface.decode(face, instance, primitive, attr.barycentrics);
    hit.status = PathStatus.Scatter;
    let triangle = emitter::load_hit_triangle(face, primitive);
    hit.endpoint = emitter::surface_point(triangle, attr.barycentrics);
#if OPTICAL_GUIDES
    // shooting 只在同一帧验证光路拓扑；这里的 TLAS 槽不作为跨帧稳定身份。
    hit.instance = instance;
    hit.quad = face.first_quad + face.quad;
#endif
    let view = -WorldRayDirection();
    let geometric =
        dot(hit.endpoint.normal, view) < 0. ? -hit.endpoint.normal : hit.endpoint.normal;
    let feature = world_feature(face);
    if (feature && (face.flags & FEATURE_BEAM) != 0) {
        hit.status = PathStatus.Overlay;
        hit.color = emitter::rec2020(texel.texel.rgb) * texel.texel.a;
        return;
    }
    let translucent = (face.flags & TRANSLUCENT) != 0 && !feature;
    let entry =
        !feature && (translucent || can_decode(mers::DIELECTRIC)) ? dielectric::entry_at(texel) : 0;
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
    } else if (!feature) {
        preset = emitter::hit_material(face, texel, HIT_MATERIAL);
    }
#if !OPTICAL_GUIDES
    hit.intensity = emitter::gain(face, instance, texel, preset, HIT_MATERIAL);
    if (emission_mis && hit.intensity > 0.) {
        hit.area =
            emitter::inverse_area_pdf(face, instance, primitive, attr.barycentrics, triangle);
        hit.instance = instance;
        hit.quad = face.first_quad + face.quad;
#if OFFLINE_PHOTONS
        hit.emission_mis = 1u + uint((face.flags & SINGLE_SIDED) != 0);
        if (hit.emission_mis == 2u && HitKind() != HIT_KIND_TRIANGLE_FRONT_FACE)
            hit.intensity = 0.;
#endif
    }
#endif
    if (hit.status == PathStatus.Scatter || hit.intensity > 0.)
        hit.color = emitter::rec2020(texel.texel.rgb);
    if (hit.status == PathStatus.Dielectric)
        return;
    let use_pbr = can_decode(mers::PRESET) && (!can_decode(mers::FALLBACK) || preset.valid);
    hit.ior = use_pbr ? 1. + 1.5 * preset.auxiliary.w : 0.;
    hit.metalness = !can_decode(mers::METALLIC)   ? 0.
                    : !can_decode(mers::NONMETAL) ? 1.
                                                  : preset.channels.x;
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
                                      preset.auxiliary.xy, texel, triangle)
            : geometric;
}

// closest-hit 只解码；积分器、旧吞吐、介质、光样本不进入 payload。
[shader("closesthit")] void closest_hit_main(inout MaterialHit hit,
                                             BuiltInTriangleIntersectionAttributes attr) {
#if VIEW_FOG_PASS
    hit.status = PathStatus.Scatter;
    hit.distance = RayTCurrent();
    return;
#else
#if ACCUMULATE
    if (hit.status == PathStatus.Guide) {
        let face = load_hit_face(InstanceID(), PrimitiveIndex(), can_decode(mers::STATIC_GEOMETRY));
        hit.endpoint.position = WorldRayOrigin() + RayTCurrent() * WorldRayDirection();
        hit.instance = InstanceID();
        hit.quad = face.first_quad + face.quad;
        return;
    }
#endif
    let emission_mis = hit.emission_mis != 0;
    decode_hit(hit, attr, emission_mis);
    hit.distance = RayTCurrent();
#endif
}[shader("miss")] void miss_main(inout MaterialHit hit) {
#if !VIEW_FOG_PASS && !OPTICAL_GUIDES
    if (hit.status == PathStatus.Scatter || hit.status == PathStatus.SolarShadow ||
        hit.status == PathStatus.EmitterShadow)
        evaluate_environment(hit);
#endif
    hit.status = PathStatus.Miss;
    hit.distance = RayTCurrent();
}

// 介质边界两面都参与追踪；叶片等遮罩保持逐纹素裁切。
[shader("anyhit")] func any_hit_main(inout hit : MaterialHit,
                                     attr : BuiltInTriangleIntersectionAttributes) {
    let instance = InstanceID();
    let primitive = PrimitiveIndex();
    let face = load_coverage_face(instance, primitive);
    if (world_feature(face)) {
        let casts_shadow = (face.flags & FEATURE_NO_SHADOW) == 0;
        let shadow = hit.status == PathStatus.Shadow || hit.status == PathStatus.SolarShadow ||
                     hit.status == PathStatus.EmitterShadow;
        let beam = (face.flags & FEATURE_BEAM) != 0;
        if ((!casts_shadow && (shadow || VIEW_FOG_PASS)) ||
            (beam && (HitKind() != HIT_KIND_TRIANGLE_FRONT_FACE || hit.status == PathStatus.Guide ||
                      OPTICAL_GUIDES))) {
            IgnoreHit();
            return;
        }
        let alpha =
            emitter::MaterialSurface.decode(face, instance, primitive, attr.barycentrics).texel.a;
        if (beam ? alpha <= 0. : alpha < CUTOUT_ALPHA)
            IgnoreHit();
        return;
    }
    // 相邻介质的共面界面只接受进入侧；普通玻璃外壁仍须双面命中才能出射。
    if ((face.flags & TRANSLUCENT) != 0) {
        if ((face.flags & SINGLE_SIDED) != 0 && HitKind() != HIT_KIND_TRIANGLE_FRONT_FACE)
            IgnoreHit();
        return;
    }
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
#if PRIMARY_SPLIT_LANE >= 0
func trace_vertex<let primary_lane : int = -1>(sampling::CyclesPure sampler, uint bounce,
                                               float initial_ior, inout PathState path,
                                               inout RayDesc ray, inout SpectralPacket radiance)
    -> bool {
#define PATH_END return false
#define PATH_LANE <primary_lane>
#include "path_vertex.slang"
#undef PATH_LANE
#undef PATH_END
    return true;
}
#endif

func trace_path(uint frame) -> float3 {
#if AB_VALIDATE
    ab_init();
#endif
#if defined(AB_FIXED_SAMPLE)
    let sampler = path_sampler(AB_FIXED_SAMPLE);
#else
    let sampler = path_sampler(frame);
#endif
#if PRIMARY_SPLIT_LANE >= 0
    // 同一像素两条路径共用相机点、波长包和已投影的视距雾；散射和灯光使用独立索引。
    let camera_sampler = path_sampler();
#else
    let camera_sampler = sampler;
#endif
#if RR_COLOR
    var ray = camera_ray(params.camera, 0.5 + params.rr_jitter);
#else
    var ray = camera_ray(params.camera, camera_sampler.sample_2d(CAMERA_JITTER));
#endif
    PathState path = {};
    path.wavelength_sample = wavelength_sample(camera_sampler);
    path.wavelengths = spectral::wavelengths(path.wavelength_sample.u, path.wavelength_sample.hero);
    path.throughput = path.pdf_weights = SpectralPacket(1. / float(SPECTRAL_CHANNELS));
    let medium = params.camera.origin.w != 0. ? dielectric::water() : dielectric::AIR;
    path.extinction = spectral::unbounded_coefficients(medium.xyz);
    path.medium_ior = medium.w;
    let initial_ior = path.medium_ior;
    SpectralPacket radiance = SpectralPacket(0.);
#if PRIMARY_SPLIT_LANE >= 0
    // 首面在循环外，后续反弹只实例化普通提案。
    if (trace_vertex<PRIMARY_SPLIT_LANE>(sampler, 0, initial_ior, path, ray, radiance))
        for (uint bounce = 1; bounce < MAX_BOUNCES; ++bounce) {
#else
    for (uint bounce = 0; bounce < MAX_BOUNCES; ++bounce) {
#endif
#define PATH_END break
#define PATH_LANE
#include "path_vertex.slang"
#undef PATH_LANE
#undef PATH_END
        }
    FinishCall finish = {};
    finish.nm = path.wavelengths;
    finish.radiance = radiance;
    finish.sample_u = path.wavelength_sample.u;
    finish.hero = path.wavelength_sample.hero;
#if AB_INLINE & 1
    execute_finish(finish);
#else
    CallShader(STAGE_FINISH, finish);
#endif
    return finish.rgb;
}
#endif

#if ACCUMULATE
// 历史记录由两个 uint4 构成，第一项保存线性 RGB 均值和累计权重，第二项标识静态曲面。
func reproject(uint2 pixel, uint2 size, float3 sample_value) -> float4 {
    // 稳定的中心可见性独立于颜色射线的亚像素抖动，避免轮廓的历史只累积单侧材质。
    let ray = camera_ray(params.camera);
    var guide : MaterialHit = {PathStatus.Guide};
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

#if RR_COLOR
[[vk::binding(11, 0)]] [[vk::image_format("rgba16f")]] RWTexture2D<float4> rr_noisy;
#endif

#if VIEW_FOG_PASS
#include "view_fog.slang"
#elif OPTICAL_GUIDES
#include "rr_guides.slang"
#else
#if PRIMARY_SPLIT_LANE >= 0
[[vk::binding(10, 0)]] RWStructuredBuffer<float4> primary_radiance;
#endif
[shader("raygeneration")] func raygen_main() {
    let pixel = DispatchRaysIndex().xy;
#if PRIMARY_SPLIT_LANE >= 0
    let index = pixel.y * DispatchRaysDimensions().x + pixel.x;
    let radiance = trace_path(params.frame * 2u + PRIMARY_SPLIT_LANE);
#elif SPECTRAL_SAMPLES_PER_DISPATCH == 1
    let radiance = trace_path(params.frame);
#else
    // 高spp参考批量执行，减少每样本CPU提交；每条路径仍有独立序列索引和64跳保护。
    float3 radiance = 0.;
    [loop] for (uint sample = 0; sample < SPECTRAL_SAMPLES_PER_DISPATCH; ++sample) radiance +=
        trace_path(params.frame * SPECTRAL_SAMPLES_PER_DISPATCH + sample);
    radiance /= float(SPECTRAL_SAMPLES_PER_DISPATCH);
#endif
    let target = uint2(pixel.x, DispatchRaysDimensions().y - 1 - pixel.y);
#if PRIMARY_SPLIT_LANE == 0
    primary_radiance[index] = float4(radiance, 1.);
#else
#if PRIMARY_SPLIT_LANE == 1
    let linear = (primary_radiance[index].rgb + radiance) * 0.5;
#else
    let linear = radiance;
#endif
#if AB_VALIDATE
    // 数量/签名由 trace_path 写出；此处不覆盖。诊断图不进入 RR 或性能采样。
#elif RR_COLOR
    let v = select(isfinite(linear), clamp(linear, 0., 65504.), float3(0.));
    rr_noisy[pixel] = float4(v, 1.);
#elif ACCUMULATE && PRIMARY_SPLIT_LANE < 0
    if (params.use_history != 0)
        film[target] = reproject(pixel, DispatchRaysDimensions().xy, linear);
    else
        offline_pt::accumulate(film, target, uint2(params.history_frames, 0), linear);
#else
    film[target] = float4(linear, 1.);
#endif
#endif
}
#endif
