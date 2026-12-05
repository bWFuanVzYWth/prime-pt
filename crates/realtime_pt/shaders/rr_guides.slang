// 输入与 SDK 一致地使用左上原点，速度为去抖动后的 previous-current 像素位移。
func rr_project(Camera c, float3 d) -> float2 {
    let z = dot(d, c.forward.xyz);
    return float2(dot(d, c.right.xyz) / dot(c.right.xyz, c.right.xyz),
                  -dot(d, c.up.xyz) / dot(c.up.xyz, c.up.xyz)) /
           max(z, 1e-5);
}
func rr_motion(float3 previous_ray, float3 camera_ray) -> float2 {
    if (params.history_frames == 0)
        return 0.;
    if (dot(previous_ray, params.previous_camera.forward.xyz) <= 1e-5)
        return float2(32760.);
    return clamp(0.5 * float2(DispatchRaysDimensions().xy) *
                     (rr_project(params.previous_camera, previous_ray) -
                      rr_project(params.camera, camera_ray)),
                 -32760., 32760.);
}
struct RrGuide {
    float3 point, normal, diffuse, specular;
    float depth, roughness;
    float2 motion, spec_motion;
    float3 reflected;
    uint4 identity;
};
func rr_primary(MaterialHit hit, RayDesc ray, float incident) -> RrGuide {
    var g : RrGuide = {};
    let sky = hit.status == PathStatus.Miss;
    g.identity = sky ? uint4(0xfedcba98u, 0x76543210u, 0x13579bdfu, 0x2468ace0u) : hit.identity;
    g.point = sky ? ray.Direction : hit.endpoint.position;
    g.depth =
        sky ? 1e6 : max(0.0001, dot(g.point - params.camera.origin.xyz, params.camera.forward.xyz));
    g.motion = g.spec_motion =
        rr_motion(sky ? g.point : g.point - params.previous_camera.origin.xyz, ray.Direction);
    if (sky) {
        g.roughness = 1.;
        return g;
    }
    let glass = hit.status == PathStatus.Dielectric;
    let n = glass ? hit.endpoint.normal : hit.normal_or_extinction;
    g.normal = dot(n, ray.Direction) > 0. ? -n : n;
    g.roughness = glass ? 0. : hit.ior > 0. ? hit.roughness : 1.;
    let base = saturate(color::LinearBt2020(hit.color).to_linear_bt709().value());
    g.reflected = base;
    g.diffuse = glass ? 0. : base * (1. - hit.metalness);
    let ior = hit.ior;
    let ratio = (ior - incident) / (ior + incident);
    g.specular = ior > 0. ? lerp(float3(ratio * ratio), base, hit.metalness) : 0.;
    return g;
}
[[vk::binding(12, 0)]] [[vk::image_format("r32f")]] RWTexture2D<float> rr_depth;
[[vk::binding(13, 0)]] [[vk::image_format("rg32f")]] RWTexture2D<float2> rr_velocity;
[[vk::binding(14, 0)]] [[vk::image_format("rgba16f")]] RWTexture2D<float4> rr_normal;
[[vk::binding(15, 0)]] [[vk::image_format("rgba16f")]] RWTexture2D<float4> rr_diffuse;
[[vk::binding(16, 0)]] [[vk::image_format("rgba16f")]] RWTexture2D<float4> rr_specular;
[[vk::binding(32, 0)]] [[vk::image_format("rgba32f")]] RWTexture2D<float4> rr_reflected;
[[vk::binding(33, 0)]] [[vk::image_format("r8")]] RWTexture2D<float> rr_disocclusion;
[[vk::binding(34, 0)]] StructuredBuffer<uint4> rr_previous;
[[vk::binding(35, 0)]] RWStructuredBuffer<uint4> rr_current;
[[vk::binding(17, 0)]] [[vk::image_format("rg32f")]] RWTexture2D<float2> rr_spec_velocity;

func rr_store(uint2 pixel, RrGuide g) {
    rr_depth[pixel] = g.depth;
    rr_velocity[pixel] = g.motion;
    rr_normal[pixel] = float4(g.normal, g.roughness);
    rr_diffuse[pixel] = float4(g.diffuse, 1.);
    rr_specular[pixel] = float4(g.specular, 1.);
    rr_spec_velocity[pixel] = g.spec_motion;
    rr_reflected[pixel] = float4(g.reflected, 1.);
}

// 沿本帧实际命中的静态切平面反解上一帧针孔方向。几何法线用于相交，
// 光学法线用于 Snell 和镜面事件；表内只保存几何约束与相对 IOR。
struct Boundary {
    float3 point, geometry, optical;
    float eta; // 0 表示反射。
};

func optical_previous(Boundary chain[MAX_BOUNCES], uint count, pt::SurfacePoint target,
                      float3 guess) -> float3 {
    var launch = normalize(guess);
    for (uint iteration = 0; iteration < 6; ++iteration) {
        var origin = params.previous_camera.origin.xyz;
        var dir = launch;
        let u = normalize(cross(abs(dir.z) < 0.9 ? float3(0, 0, 1) : float3(0, 1, 0), dir));
        let v = cross(dir, u);
        float3 du = u, dv = v, pu = 0., pv = 0.;
        for (uint i = 0; i <= count; ++i) {
            float3 n = target.normal;
            float3 p = target.position;
            if (i < count) {
                n = chain[i].geometry;
                p = chain[i].point;
            }
            let denom = dot(n, dir);
            if (abs(denom) < 1e-5)
                return guess;
            let t = dot(n, p - origin) / denom;
            if (t < 0.)
                return guess;
            origin += t * dir;
            // 对平面交点求导，消掉法向位移。
            pu += t * du;
            pv += t * dv;
            pu -= dir * (dot(n, pu) / denom);
            pv -= dir * (dot(n, pv) / denom);
            if (i == count)
                break;
            let b = chain[i];
            let reflection = b.eta == 0.;
            let next = reflection ? reflect(dir, b.optical) : refract(dir, b.optical, b.eta);
            let cos_out = abs(dot(next, b.optical));
            if (cos_out < 1e-5)
                return guess;
            let scale = reflection ? 1. : b.eta;
            let slope =
                reflection ? -2. : b.eta * b.eta * abs(dot(dir, b.optical)) / cos_out - b.eta;
            du = scale * du + slope * dot(b.optical, du) * b.optical;
            dv = scale * dv + slope * dot(b.optical, dv) * b.optical;
            dir = next;
        }
        let det = dot(cross(pu, pv), target.normal);
        if (abs(det) < 1e-9)
            return guess;
        let residual = target.position - origin;
        let step = float2(dot(cross(residual, pv), target.normal),
                          dot(cross(pu, residual), target.normal)) /
                   det;
        if (!all(isfinite(step)))
            return guess;
        launch = normalize(launch + step.x * u + step.y * v);
        if (dot(step, step) < 1e-12)
            return launch;
    }
    return guess;
}

func rr_invalid(RrGuide fallback) -> RrGuide {
    fallback.identity = 0;
    return fallback;
}

// 单一确定光路；到达非离散面即停止，预算或投影退化时使用首个真实界面。
func optical_path(RayDesc camera, MaterialHit first, RrGuide fallback, float incident,
                  bool force_reflection, out bool first_reflects) -> RrGuide {
    var ray = camera;
    var hit = first;
    Boundary chain[MAX_BOUNCES];
    bool nonlinear = false;
    var identity = rr_hash(uint4(5, 6, 7, 8), asuint(incident));
    first_reflects = false;
    for (uint count = 0; count < MAX_BOUNCES; ++count) {
        if (hit.status == PathStatus.Miss) {
            var g = rr_primary(hit, camera, incident);
            g.diffuse = g.specular = 0.5;
            g.identity = rr_hash(identity, g.identity);
            return g;
        }
        identity = rr_hash(identity, hit.identity);
        let glass = hit.status == PathStatus.Dielectric;
        let mirror = hit.status == PathStatus.Scatter && hit.ior > 0. && hit.metalness == 1. &&
                     hit.roughness * hit.roughness < 1e-4;
        if (!glass && !mirror && !(force_reflection && count == 0)) {
            if (count == 0)
                return fallback;
            var g = rr_primary(hit, ray, incident);
            var p = hit.endpoint.position;
            var n = hit.endpoint.normal;
            // 平面反射从终点逆序展开。折射后用展开后的终点切面确定虚拟深度。
            for (uint j = count; j > 0; --j) {
                let b = chain[j - 1];
                if (b.eta == 0.) {
                    p = b.point + reflect(p - b.point, b.optical);
                    n = reflect(n, b.optical);
                    g.normal = reflect(g.normal, b.optical);
                }
            }
            let denom = dot(n, camera.Direction);
            if (abs(denom) < 1e-4)
                return rr_invalid(fallback);
            let t = dot(n, p - camera.Origin) / denom;
            if (!(t > 0.) || !isfinite(t))
                return rr_invalid(fallback);
            g.point = camera.Origin + t * camera.Direction;
            g.depth = t * dot(camera.Direction, params.camera.forward.xyz);
            if (dot(g.normal, camera.Direction) > 0.)
                g.normal = -g.normal;
            var previous = g.point - params.previous_camera.origin.xyz;
            if (nonlinear && params.history_frames != 0 &&
                any(camera.Origin != params.previous_camera.origin.xyz))
                previous = optical_previous(chain, count, hit.endpoint, previous);
            g.motion = rr_motion(previous, camera.Direction);
            g.identity = identity;
            return g;
        }
        if (count + 1 == MAX_BOUNCES)
            break;
        let n = glass ? hit.endpoint.normal : hit.normal_or_extinction;
        let optical = dot(n, ray.Direction) > 0. ? -n : n;
        var eta = glass && !(count == 0 && force_reflection) ? incident / hit.ior : 0.;
        var next = eta != 0. ? refract(ray.Direction, optical, eta) : float3(0.);
        if (dot(next, next) == 0.) {
            eta = 0.;
            next = reflect(ray.Direction, optical);
            if (count == 0)
                first_reflects = true;
        } else {
            incident = hit.ior;
        }
        let side = dot(next, hit.endpoint.normal) * dot(ray.Direction, hit.endpoint.normal);
        if (eta == 0. ? side >= 0. : side <= 0.)
            return rr_invalid(fallback);
        nonlinear = nonlinear || (eta != 0. && eta != 1.) ||
                    (any(optical != hit.endpoint.normal) && any(optical != -hit.endpoint.normal));
        identity = rr_hash(identity, asuint(eta));
        identity = rr_hash(identity, uint4(round((optical * 0.5 + 0.5) * 65535.), 0));
        chain[count] = {hit.endpoint.position, hit.endpoint.normal, optical, eta};
        ray.Origin = pt::offset_origin(hit.endpoint, next);
        ray.Direction = normalize(next);
        ray.TMin = 0.;
        hit = {};
        trace_material(ray, hit);
    }
    return rr_invalid(fallback);
}

func rr_matches(uint2 pixel, float2 motion, uint lane, uint4 identity) -> bool {
    if (params.history_frames == 0 || rr_previous[0].z == 0 || all(identity == 0))
        return false;
    let size = int2(DispatchRaysDimensions().xy);
    let previous = float2(pixel) + motion + params.rr_jitter - asfloat(rr_previous[0].xy);
    if (!all(isfinite(previous)) || any(previous < 0.) || any(previous > float2(size - 1)))
        return false;
    let base = int2(floor(previous));
    let weight = frac(previous);
    // 仅接受落在有效重投影双线性足迹内的身份；不能采到远处的同名表面。
    for (int y = 0; y < 2; ++y)
        for (int x = 0; x < 2; ++x) {
            let q = base + int2(x, y);
            let w = (x == 0 ? 1. - weight.x : weight.x) * (y == 0 ? 1. - weight.y : weight.y);
            if (w <= 0.01 || any(q >= size))
                continue;
            let index = 1 + 2 * (uint(q.y) * uint(size.x) + uint(q.x)) + lane;
            if (all(rr_previous[index] == identity))
                return true;
        }
    return false;
}

[shader("raygeneration")] func raygen_main() {
    let ray = camera_ray(params.camera, 0.5 + params.rr_jitter);
    var first : MaterialHit = {};
    trace_material(ray, first);
    if (params.view_fog_enabled != 0) {
        let pixel = DispatchRaysIndex().xy;
        atmosphere::store_view_depth(
            params.view_fog, pixel.y * DispatchRaysDimensions().x + pixel.x,
            atmosphere::ViewDepth(first.distance, first.status == PathStatus.Miss));
    }
    let incident = params.camera.origin.w != 0. ? 1.333 : 1.;
    let front = rr_primary(first, ray, incident);
    bool shared;
    var main = optical_path(ray, first, front, incident, false, shared);
    main.spec_motion = main.motion;
    if (first.status == PathStatus.Dielectric && !shared)
        main.specular = front.specular;
    var reflection = main;
    // 首帧也追踪反射终点，确保 ReflectedAlbedo 和下一帧身份完整。
    if (!shared && any(front.specular > 0.)) {
        bool ignored;
        reflection = optical_path(ray, first, front, incident, true, ignored);
        main.spec_motion = reflection.motion;
    }
    main.reflected = reflection.reflected;
    let pixel = DispatchRaysIndex().xy;
    let index = 1 + 2 * (pixel.y * DispatchRaysDimensions().x + pixel.x);
    rr_current[index] = main.identity;
    rr_current[index + 1] = reflection.identity;
    if (all(pixel == 0))
        rr_current[0] = uint4(asuint(params.rr_jitter), 1, 0);
    rr_disocclusion[pixel] = rr_matches(pixel, main.motion, 0, main.identity) &&
                                     rr_matches(pixel, main.spec_motion, 1, reflection.identity)
                                 ? 0.
                                 : 1.;
    rr_store(DispatchRaysIndex().xy, main);
}
