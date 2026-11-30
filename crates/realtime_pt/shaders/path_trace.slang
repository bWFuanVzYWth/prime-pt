import brdf;
import camera;
import color;
import lighting;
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

static const uint POSITION_WORDS = 12;
typealias MaterialSurface = Surface<true, POSITION_WORDS>;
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

    PathStatus status;
    // Lambert 的两条出射线共享几何法线同一侧的安全起点。
    float3 origin;
    float3 next_direction;
    lighting::LightSample light;
    float3 direct_weight;

    [mutating] func shade(face : Face, primitive : uint, bary : float2, texel : float4) {
        let endpoint = surface_point(face, primitive, bary);
        let normal =
            dot(endpoint.normal, WorldRayDirection()) > 0. ? -endpoint.normal : endpoint.normal;

        let albedo = color::LinearBt709(texel.rgb).to_linear_bt2020().value();
        let reflected = throughput * albedo;
        if (!any(reflected > 0.))
            return;

        origin = pt::offset_origin(endpoint, normal);
        // TODO: 在此用 light BVH 选灯，把选灯和灯上采样的 PDF 计入直接光权重。
        let sun_sample = lighting::sample_sun(params.sun);
        let cosine = dot(normal, sun_sample.direction);
        if (cosine > 0.) {
            light = sun_sample;
            direct_weight = brdf::lambertian_eval(reflected) * cosine;
        }

        // 直接光已按入射吞吐量结算权重，即使在这里终止路径仍可送去查询阴影。
        let depth = bounce + 1;
        if (depth == MAX_BOUNCES)
            return;
        let domain = bounce << 2;
        throughput = reflected;
        if (depth >= ROULETTE_START) {
            let survival = pt::rouletteProbability(reflected);
            if (sampler.sample_1d(domain | ROULETTE) >= survival)
                return;
            throughput /= survival;
        }
        next_direction = brdf::lambertian_sample(normal, sampler.sample_2d(domain | BSDF_UV));
        status = PathStatus.Scatter;
    }
};

[shader("miss")] func miss_main(inout hit : PathPayload) { hit.status = PathStatus.Miss; }

func vertex(words : uint *, index : uint) -> float3 {
    let p = words + 3 * index;
    return asfloat(uint3(p[0], p[1], p[2]));
}

func surface_point(face : Face, primitive : uint, bary : float2) -> pt::SurfacePoint {
    let vertices = face.words + 1 + 9 * face.words[0] + POSITION_WORDS * face.quad;
    let middle = 1 + (primitive & 1);
    return pt::triangle_point(vertex(vertices, 0), vertex(vertices, middle),
                              vertex(vertices, middle + 1), bary, ObjectToWorld3x4(),
                              WorldToObject3x4());
}

[shader("closesthit")] func closest_hit_main(inout hit : PathPayload,
                                             attr : BuiltInTriangleIntersectionAttributes) {
    let instance = InstanceID();
    let primitive = PrimitiveIndex();
    let face = load_face(instance, primitive);
    let texel = MaterialSurface.decode(face, instance, primitive, attr.barycentrics);
    hit.shade(face, primitive, attr.barycentrics, texel);
}

    // 图元和射线共同确定覆盖率样本，阴影使用独立的种子。
    [shader("anyhit")] func
    any_hit_main(inout hit : PathPayload, attr : BuiltInTriangleIntersectionAttributes) {
    let instance = InstanceID();
    let primitive = PrimitiveIndex();
    let face = load_face(instance, primitive);
    let candidate = classify_candidate(face.flags, CUTOUT | TRANSLUCENT);
    if (candidate != Candidate.SampleAlpha) {
        if (candidate == Candidate.Reject)
            IgnoreHit();
        return;
    }
    let alpha = MaterialSurface.alpha(face, instance, primitive, attr.barycentrics);
    if ((face.flags & CUTOUT) != 0) {
        if (alpha < CUTOUT_ALPHA)
            IgnoreHit();
        return;
    }
    let bits = sampling::pcg4d(uint4(hit.coverage_seed, instance, primitive, 0)).x;
    let u = float(bits >> 8) * (1. / 16777216.);
    if (u >= alpha)
        IgnoreHit();
}

func visible_light(PathPayload hit, uint seed) -> float3 {
    let light = hit.light;
    if (light.distance == 0.)
        return 0.;
    var shadow : PathPayload = {seed, hit.sampler};
    RayDesc ray = {hit.origin, 0., light.direction, light.distance};
    TraceRay(scene,
             SURFACE_RAY_FLAGS | RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH |
                 RAY_FLAG_SKIP_CLOSEST_HIT_SHADER,
             0xff, 0, 0, 0, ray, shadow);
    return shadow.status == PathStatus.Miss ? light.irradiance() : float3(0.);
}

func trace_path(uint2 pixel) -> float3 {
    if (params.sun.y <= 0.)
        return 0.;
    let sampler = sampling::CyclesPure(pixel, params.frame, 0xc6c9dc26u, 1);
    var ray = camera_ray(params.camera, sampler.sample_2d(CAMERA_JITTER));
    let coverage = sampling::pcg4d(uint4(pixel, params.frame, 0)).x;
    var throughput = float3(1.);
    var radiance = float3(0.);
    for (uint bounce = 0; bounce < MAX_BOUNCES; ++bounce) {
        let seed = coverage + 2 * bounce;
        var hit : PathPayload = {seed, sampler, bounce, throughput};
        // TODO: 启用 SER 后，在遍历取得命中与调用材质 closest-hit 之间重排。
        TraceRay(scene, SURFACE_RAY_FLAGS, 0xff, 0, 0, 0, ray, hit);
        if (hit.status == PathStatus.Miss) {
            radiance += throughput * lighting::sky_radiance(ray.Direction, params.sun.y);
            break;
        }
        radiance += hit.direct_weight * visible_light(hit, seed + 1);
        if (hit.status == PathStatus.Stop)
            break;
        throughput = hit.throughput;
        ray.Origin = hit.origin;
        ray.TMin = 0.;
        ray.Direction = hit.next_direction;
    }
    return radiance;
}

[shader("raygeneration")] func raygen_main() {
    let pixel = DispatchRaysIndex().xy;
    let radiance = color::LinearBt2020(trace_path(pixel));
    let srgb = radiance.to_linear_bt709().to_bt709().value();
    film[uint2(pixel.x, DispatchRaysDimensions().y - 1 - pixel.y)] = float4(srgb, 1.);
}
