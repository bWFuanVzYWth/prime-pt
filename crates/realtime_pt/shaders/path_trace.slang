import brdf;
import camera;
import color;
import emitter;
import lighting;
import material_trace;
import pt;
import sampling;
import surface;

struct Params {
    Camera camera;
    float3 sun;
    uint frame;
};
[[vk::binding(1, 0)]] [[vk::image_format("rgba8")]]
RWTexture2D<float4> film;
[[vk::binding(5, 0)]]
ConstantBuffer<Params> params;

static const uint MAX_BOUNCES = 64;
static const uint ROULETTE_START = 5;
static const uint CAMERA_JITTER = 0, BSDF_UV = 2, ROULETTE = 3;

enum PathStatus {
    Stop,
    Scatter,
    Miss
};

struct PathPayload {
    uint coverage_seed;
    sampling::CyclesPure sampler;
    uint bounce;
    float3 throughput;
    float3 previous_point;
    // 入射时为 BSDF PDF / 局部灯概率，返回 raygen 时复用为当前面的局部灯概率。
    float pdf_ratio_or_local_p;

    PathStatus status;
    // Lambert 的两条出射线共享几何法线同一侧的安全起点。
    float3 origin;
    float3 normal;
    lighting::LightSample light;
    float direct_weight;
    float emission;

    [mutating] func shade(face : Face, primitive : uint, bary : float2, sampled : SurfaceSample) {
        let reflected = throughput * emitter::rec2020(sampled.texel.rgb);
        if (!any(reflected > 0.))
            return;
        let endpoint = emitter::surface_point(face, primitive, bary);
        normal =
            dot(endpoint.normal, WorldRayDirection()) > 0. ? -endpoint.normal : endpoint.normal;
        let intensity = emitter::strength(face, InstanceID(), sampled.overlay_level);
        if (intensity > 0.) {
            let weight = lighting::emission_weight(endpoint, face, InstanceID(), previous_point,
                                                   pdf_ratio_or_local_p);
            emission = intensity * weight;
        }
        origin = pt::offset_origin(endpoint, normal);
        let depth = bounce + 1;
        let domain = bounce << 3;
        let local_p =
            lighting::local_probability(params.sun.y > 0. && dot(normal, params.sun) > 0.);
        direct_weight = lighting::sample(endpoint, normal, params.sun, local_p, sampler, domain,
                                         depth < MAX_BOUNCES, light);
        throughput = reflected;
        previous_point = endpoint.position;
        pdf_ratio_or_local_p = local_p;
        status = PathStatus.Scatter;
    }
};

[shader("miss")] func miss_main(inout hit : PathPayload) { hit.status = PathStatus.Miss; }

    [shader("closesthit")] func
    closest_hit_main(inout hit : PathPayload, attr : BuiltInTriangleIntersectionAttributes) {
    let instance = InstanceID();
    let primitive = PrimitiveIndex();
    let face = load_hit_face(instance, primitive);
    let texel = emitter::MaterialSurface.decode(face, instance, primitive, attr.barycentrics);
    hit.shade(face, primitive, attr.barycentrics, texel);
}

// 图元和射线共同确定覆盖率样本，阴影使用独立的种子。
[shader("anyhit")] func any_hit_main(inout hit : PathPayload,
                                     attr : BuiltInTriangleIntersectionAttributes) {
    let instance = InstanceID();
    let primitive = PrimitiveIndex();
    let face = load_hit_face(instance, primitive);
    let candidate = classify_candidate(face.flags, CUTOUT | TRANSLUCENT);
    if (candidate != Candidate.SampleAlpha) {
        if (candidate == Candidate.Reject)
            IgnoreHit();
        return;
    }
    if ((face.flags & CUTOUT) != 0) {
        if (emitter::MaterialSurface.decode(face, instance, primitive, attr.barycentrics).texel.a <
            CUTOUT_ALPHA)
            IgnoreHit();
        return;
    }
    let bits = sampling::pcg4d(uint4(hit.coverage_seed, instance, primitive, 0)).x;
    let u = float(bits >> 8) * (1. / 16777216.);
    if (face.fixedRect) {
        if (!stochastic_alpha(face, primitive, attr.barycentrics, u))
            IgnoreHit();
    } else if (u >= emitter::MaterialSurface.decode(face, instance, primitive, attr.barycentrics)
                        .texel.a)
        IgnoreHit();
}

func visible_light(float3 origin, lighting::LightSample light, uint seed) -> float3 {
    if (light.t_max == 0.)
        return 0.;
    // 阴影命中仅读 coverage_seed；给未使用的采样器传编译期常量。
    var shadow : PathPayload = {seed, sampling::CyclesPure(uint2(0), 0, 0, 1)};
    RayDesc ray = {origin, 0., light.direction, light.t_max};
    TraceRay(scene,
             SURFACE_RAY_FLAGS | RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH |
                 RAY_FLAG_SKIP_CLOSEST_HIT_SHADER,
             0xff, 0, 0, 0, ray, shadow);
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
        var hit : PathPayload = {seed,       sampler,        bounce,
                                 throughput, previous_point, previous_bsdf_over_local};
        trace_material(ray, hit);
        if (hit.status == PathStatus.Miss) {
            radiance += throughput * lighting::sky_radiance(ray.Direction, params.sun.y);
            break;
        }
        if (hit.status == PathStatus.Stop)
            break;
        let visibility = visible_light(hit.origin, hit.light, seed + 1);
        throughput = hit.throughput;
        radiance += throughput * hit.emission +
                    (brdf::lambertian_eval(throughput) * hit.direct_weight) * visibility;
        let depth = bounce + 1;
        if (depth == MAX_BOUNCES)
            break;
        // 阴影查询结束后才生成下一跳，方向和 BSDF PDF 无需跨 TraceRay 保活。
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
        ray.Direction = brdf::lambertian_sample(hit.normal, sampler.sample_2d(domain | BSDF_UV));
        let local_p = hit.pdf_ratio_or_local_p;
        previous_bsdf_over_local =
            local_p > 0. ? brdf::lambertian_pdf(hit.normal, ray.Direction) / local_p : 0.;
    }
    return radiance;
}

[shader("raygeneration")] func raygen_main() {
    let pixel = DispatchRaysIndex().xy;
    let radiance = color::LinearBt2020(trace_path(pixel));
    let srgb = radiance.to_linear_bt709().to_bt709().value();
    film[uint2(pixel.x, DispatchRaysDimensions().y - 1 - pixel.y)] = float4(srgb, 1.);
}
