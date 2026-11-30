import brdf;
import color;
import pt;
import sampling;
#include "camera.slang"

struct Params {
    Camera camera;
    float3 sun;
    uint frame;
};
#define FILM_FORMAT "rgba8"
#define POSITION_WORDS_PER_QUAD 12
#define DECODE_RGB(rgb) color::Bt709(rgb).to_linear_bt709().value()
#include "surface.slang"

struct PathHit {
    pt::SurfacePoint point;
    uint primitive, instance;
    float2 bary;
    uint coverage_seed;
};
static const uint MISS = 0xffffffffu;

[shader("miss")] func miss_main(inout hit : PathHit) { hit.primitive = MISS; }

func vertex(words : uint *, index : uint) -> float3 {
    let p = words + 3 * index;
    return asfloat(uint3(p[0], p[1], p[2]));
}

[shader("closesthit")] func closest_hit_main(inout hit : PathHit,
                                             attr : BuiltInTriangleIntersectionAttributes) {
    hit.instance = InstanceID();
    hit.primitive = PrimitiveIndex();
    hit.bary = attr.barycentrics;
    let words = geometries[hit.instance].words;
    let vertices = words + 1 + 9 * words[0] + 12 * (hit.primitive >> 1);
    let middle = 1 + (hit.primitive & 1);
    hit.point = pt::triangle_point(vertex(vertices, 0), vertex(vertices, middle),
                                   vertex(vertices, middle + 1), hit.bary, ObjectToWorld3x4(),
                                   WorldToObject3x4());
}

    // 半透明纹素按覆盖率随机接受，阴影与散射光线使用独立的随机流。
    // 用图元 ID 定址，遍历候选交点的先后顺序不影响结果。
    [shader("anyhit")] func
    any_hit_main(inout hit : PathHit, attr : BuiltInTriangleIntersectionAttributes) {
    let instance = InstanceID();
    let primitive = PrimitiveIndex();
    let face = load_face(instance, primitive);
    let candidate = classify_candidate(face.flags, CUTOUT | TRANSLUCENT);
    if (candidate != Candidate.SampleAlpha) {
        if (candidate == Candidate.Reject)
            IgnoreHit();
        return;
    }
    let alpha = surface(face, instance, primitive, attr.barycentrics).a;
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

func sun_visible(origin : float3, direction : float3, seed : uint) -> bool {
    var shadow : PathHit = {};
    shadow.coverage_seed = seed;
    RayDesc ray = {origin, 0., direction, 1e6};
    TraceRay(scene,
             SURFACE_RAY_FLAGS | RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH |
                 RAY_FLAG_SKIP_CLOSEST_HIT_SHADER,
             0xff, 0, 0, 0, ray, shadow);
    return shadow.primitive == MISS;
}

// 沿用 Cornell Box 的 Owen 扰乱 Sobol 采样域、深度上限和轮盘赌起点。
static const uint MAX_BOUNCES = 64;
static const uint ROULETTE_START = 5;
static const uint CAMERA_JITTER = 0, BSDF_UV = 2, ROULETTE = 3;

func trace_path(uint2 pixel) -> float3 {
    if (params.sun.y <= 0.)
        return 0.;
    // 每帧单独扰乱像素的 Morton 序列，低差异分布用于本帧相邻像素。
    let sampler = sampling::CyclesPure(pixel, params.frame, 0xc6c9dc26u, 1);
    var ray = camera_ray(params.camera, sampler.sample_2d(CAMERA_JITTER));
    var throughput = float3(1);
    var radiance = float3(0);
    let sky = 0.12 * saturate(params.sun.y * 8.);
    // 覆盖率单独定址。只在 any-hit 遇到半透明面时生成随机数。
    let coverage = sampling::pcg4d(uint4(pixel, params.frame, 0)).x;
    for (uint bounce = 0; bounce < MAX_BOUNCES; ++bounce) {
        let ray_seed = coverage + 2 * bounce;
        var hit : PathHit = {};
        hit.coverage_seed = ray_seed;
        TraceRay(scene, SURFACE_RAY_FLAGS, 0xff, 0, 0, 0, ray, hit);
        if (hit.primitive == MISS) {
            if (ray.Direction.y > 0.)
                radiance += throughput * sky;
            break;
        }
        let face = load_face(hit.instance, hit.primitive);
        let texel = surface(face, hit.instance, hit.primitive, hit.bary);
        let albedo = color::LinearBt709(texel.rgb).to_linear_bt2020().value();
        throughput *= albedo;
        if (!any(throughput > 0.))
            break;

        let normal =
            dot(hit.point.normal, ray.Direction) > 0. ? -hit.point.normal : hit.point.normal;
        // 两种出射光线均在同一半球，只需求一次安全起点。
        let origin = pt::offset_origin(hit.point, normal);
        let cosine = dot(normal, params.sun);
        // 平行光法向辐照度为 π，正好抵消 Lambert BRDF 的 1/π。
        if (cosine > 0. && sun_visible(origin, params.sun, ray_seed + 1))
            radiance += throughput * cosine;

        if (bounce + 1 == MAX_BOUNCES)
            break;
        let domain = bounce << 2;
        if (bounce + 1 >= ROULETTE_START) {
            let survive = pt::rouletteProbability(throughput);
            if (sampler.sample_1d(domain | ROULETTE) >= survive)
                break;
            throughput /= survive;
        }
        ray.Origin = origin;
        ray.TMin = 0.;
        ray.Direction = brdf::lambertian_sample(normal, sampler.sample_2d(domain | BSDF_UV));
    }
    return radiance;
}

[shader("raygeneration")] func raygen_main() {
    let pixel = DispatchRaysIndex().xy;
    let radiance = color::LinearBt2020(trace_path(pixel));
    let srgb = radiance.to_linear_bt709().to_bt709().value();
    film[uint2(pixel.x, DispatchRaysDimensions().y - 1 - pixel.y)] = float4(srgb, 1.);
}
