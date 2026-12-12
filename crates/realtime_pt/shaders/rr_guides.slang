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
};
func rr_primary(MaterialHit hit, RayDesc ray, float incident) -> RrGuide {
    var g : RrGuide = {};
    let sky = hit.status == PathStatus.Miss;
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
[[vk::binding(17, 0)]] [[vk::image_format("rg32f")]] RWTexture2D<float2> rr_spec_velocity;

func rr_store(uint2 pixel, RrGuide g) {
    rr_depth[pixel] = g.depth;
    rr_velocity[pixel] = g.motion;
    rr_normal[pixel] = float4(g.normal, g.roughness);
    rr_diffuse[pixel] = float4(g.diffuse, 1.);
    rr_specular[pixel] = float4(g.specular, 1.);
    rr_spec_velocity[pixel] = g.spec_motion;
}

// 首界面只保留几何与光学属性，不让完整 MaterialHit / RrGuide 跨另一条光路存活。
struct GuideBoundary {
    pt::SurfacePoint point;
    float3 optical;
    float ior; // 0 表示强制反射，正值为透射后的绝对 IOR。
    uint2 identity;
};
struct GuideTarget {
    float3 position, normal;
    uint2 identity, chain;
    uint count;
};
// 仅在射线求解中保留角方向的两列微分，不保存整条界面链。
struct GuideDifferential {
    float3 origin, pu, pv, du, dv;
};
func guide_mirror(MaterialHit hit) -> bool {
    return hit.status == PathStatus.Scatter && hit.ior > 0. && hit.metalness == 1. &&
           hit.roughness * hit.roughness < 1e-4;
}
func guide_boundary(MaterialHit hit, bool reflection) -> GuideBoundary {
    return {hit.endpoint,
            hit.status == PathStatus.Dielectric ? hit.endpoint.normal : hit.normal_or_extinction,
            hit.status == PathStatus.Dielectric && !reflection ? hit.ior : 0.,
            uint2(hit.instance, hit.quad)};
}
func guide_hash(uint2 state, uint2 identity, float eta) -> uint2 {
    state = (state ^ identity) * uint2(16777619u, 2246822519u);
    return (state ^ asuint(eta)) * uint2(3266489917u, 668265263u);
}
func guide_direction(float3 direction, GuideBoundary boundary, inout float incident, out float eta)
    -> float3 {
    let optical = dot(boundary.optical, direction) > 0. ? -boundary.optical : boundary.optical;
    eta = boundary.ior > 0. ? incident / boundary.ior : 0.;
    var next = eta > 0. ? refract(direction, optical, eta) : float3(0.);
    if (dot(next, next) == 0.) {
        eta = 0.;
        next = reflect(direction, optical);
    } else
        incident = boundary.ior;
    return normalize(next);
}
func guide_side(float3 direction, float3 next, GuideBoundary b, float eta) -> bool {
    let side = dot(direction, b.point.normal) * dot(next, b.point.normal);
    return eta == 0. ? side < 0. : side > 0.;
}
// M 是按遇见顺序右乘的平面反射展开；12 个 FP32 标量替代 64 项 Boundary 数组。
func guide_reflect(inout float3x4 m, GuideBoundary b) {
    let plane = 2. * dot(b.optical, b.point.position);
    for (uint row = 0; row < 3; ++row) {
        let projection = dot(m[row].xyz, b.optical);
        m[row] = float4(m[row].xyz - 2. * projection * b.optical, m[row].w + projection * plane);
    }
}
func guide_intersect(inout GuideDifferential d, float3 direction, float3 point, float3 normal)
    -> bool {
    let denom = dot(normal, direction);
    if (abs(denom) < 1e-5)
        return false;
    let t = dot(normal, point - d.origin) / denom;
    if (t < 0.)
        return false;
    d.origin += t * direction;
    d.pu += t * d.du;
    d.pv += t * d.dv;
    d.pu -= direction * (dot(normal, d.pu) / denom);
    d.pv -= direction * (dot(normal, d.pv) / denom);
    return true;
}
// 对实际同拓扑光路进行 Newton shooting；收敛阈值为输入像素 0.01，不接受未验证的线性外推。
// 保留原来的六次求解预算和每条射线的 64 跳安全上限。拓扑变化代表无可复用历史。
func guide_previous(GuideTarget target, float3 guess, float initial_ior, bool force_reflection,
                    out float3 result) -> bool {
    var launch = normalize(guess);
    for (uint iteration = 0; iteration < 6; ++iteration) {
        let u = normalize(cross(abs(launch.z) < 0.9 ? float3(0, 0, 1) : float3(0, 1, 0), launch));
        let v = cross(launch, u);
        GuideDifferential d = {params.previous_camera.origin.xyz, 0., 0., u, v};
        RayDesc ray = {d.origin, 0., launch, 1e6};
        var incident = initial_ior;
        uint2 chain = uint2(2166136261u, 374761393u);
        bool updated = false;
        for (uint count = 0; count < MAX_BOUNCES; ++count) {
            // 折射后初猜可能落在接收面的相邻方块。迭代时延拓已知目标平面，
            // 收敛后才追踪末段并验证可见性，不能把初猜的遮挡当成最终遮挡。
            if (count == target.count) {
                if (any(chain != target.chain) ||
                    !guide_intersect(d, ray.Direction, target.position, target.normal))
                    return false;
                let det = dot(cross(d.pu, d.pv), target.normal);
                if (abs(det) < 1e-9)
                    return false;
                let residual = target.position - d.origin;
                let step = float2(dot(cross(residual, d.pv), target.normal),
                                  dot(cross(d.pu, residual), target.normal)) /
                           det;
                if (!all(isfinite(step)))
                    return false;
                let next = normalize(launch + step.x * u + step.y * v);
                let pixels = 0.5 * float2(DispatchRaysDimensions().xy) *
                             (rr_project(params.previous_camera, next) -
                              rr_project(params.previous_camera, launch));
                if (max(abs(pixels.x), abs(pixels.y)) <= 0.01) {
                    var check : MaterialHit = {};
                    trace_material(ray, check);
                    if (check.status == PathStatus.Miss || check.status == PathStatus.Dielectric ||
                        guide_mirror(check) ||
                        any(uint2(check.instance, check.quad) != target.identity))
                        return false;
                    result = next;
                    return true;
                }
                launch = next;
                updated = true;
                break;
            }
            var hit : MaterialHit = {};
            trace_material(ray, hit);
            if (hit.status == PathStatus.Miss)
                return false;
            let identity = uint2(hit.instance, hit.quad);
            if (!guide_intersect(d, ray.Direction, hit.endpoint.position, hit.endpoint.normal))
                return false;
            let boundary = hit.status == PathStatus.Dielectric || guide_mirror(hit) ||
                           (count == 0 && force_reflection);
            if (!boundary || count + 1 == MAX_BOUNCES)
                return false;
            let b = guide_boundary(hit, count == 0 && force_reflection);
            float eta;
            let next = guide_direction(ray.Direction, b, incident, eta);
            if (!guide_side(ray.Direction, next, b, eta))
                return false;
            let optical = dot(b.optical, ray.Direction) > 0. ? -b.optical : b.optical;
            let cosine = abs(dot(next, optical));
            if (cosine < 1e-5)
                return false;
            let scale = eta == 0. ? 1. : eta;
            let slope =
                eta == 0. ? -2. : eta * eta * abs(dot(ray.Direction, optical)) / cosine - eta;
            d.du = scale * d.du + slope * dot(optical, d.du) * optical;
            d.dv = scale * d.dv + slope * dot(optical, d.dv) * optical;
            chain = guide_hash(chain, identity, eta);
            ray.Origin = pt::offset_origin(hit.endpoint, next);
            ray.Direction = next;
        }
        if (!updated)
            return false;
    }
    return false;
}
func guide_finish(RrGuide g, float2 motion, bool specular_only, float front_specular) {
    let pixel = DispatchRaysIndex().xy;
    if (specular_only)
        rr_spec_velocity[pixel] = motion;
    else {
        if (front_specular >= 0.)
            g.specular = front_specular;
        g.motion = g.spec_motion = motion;
        rr_store(pixel, g);
    }
}
// 先完成并发布几何 guide，再求解运动；其余输出不跨 shooting 的 TraceRay 存活。
func guide_motion(GuideTarget target, float3 guess, float initial_ior, bool force_reflection,
                  bool specular_only) {
    float3 previous;
    let pixel = DispatchRaysIndex().xy;
    let motion =
        guide_previous(target, guess, initial_ior, force_reflection, previous)
            ? rr_motion(previous, camera_ray(params.camera, 0.5 + params.rr_jitter).Direction)
            : float2(32760.);
    if (!specular_only)
        rr_velocity[pixel] = motion;
    rr_spec_velocity[pixel] = motion;
}
func optical_path(GuideBoundary first, float initial_ior, bool force_reflection, bool specular_only,
                  float front_specular) {
    let camera = camera_ray(params.camera, 0.5 + params.rr_jitter);
    var ray = camera;
    var incident = initial_ior;
    var b = first;
    float eta;
    let next = guide_direction(ray.Direction, b, incident, eta);
    if (!guide_side(ray.Direction, next, b, eta))
        return;
    float3x4 unfold = float3x4(1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0);
    if (eta == 0.)
        guide_reflect(unfold, b);
    bool nonlinear = (eta != 0. && eta != 1.) ||
                     (any(b.optical != b.point.normal) && any(b.optical != -b.point.normal));
    uint2 chain = guide_hash(uint2(2166136261u, 374761393u), b.identity, eta);
    ray.Origin = pt::offset_origin(b.point, next);
    ray.Direction = next;
    for (uint count = 1; count < MAX_BOUNCES; ++count) {
        var hit : MaterialHit = {};
        trace_material(ray, hit);
        if (hit.status == PathStatus.Miss) {
            var g = rr_primary(hit, camera, incident);
            g.diffuse = g.specular = 0.5;
            guide_finish(g, g.motion, specular_only, front_specular);
            return;
        }
        let glass = hit.status == PathStatus.Dielectric;
        if (!glass && !guide_mirror(hit)) {
            var g = rr_primary(hit, ray, incident);
            let point = mul(unfold, float4(hit.endpoint.position, 1.));
            let normal = mul((float3x3)unfold, hit.endpoint.normal);
            g.normal = mul((float3x3)unfold, g.normal);
            let denom = dot(normal, camera.Direction);
            if (abs(denom) < 1e-4)
                return;
            let t = dot(normal, point - camera.Origin) / denom;
            if (!(t > 0.) || !isfinite(t))
                return;
            g.point = camera.Origin + t * camera.Direction;
            g.depth = t * dot(camera.Direction, params.camera.forward.xyz);
            if (dot(g.normal, camera.Direction) > 0.)
                g.normal = -g.normal;
            let guess = g.point - params.previous_camera.origin.xyz;
            let motion = rr_motion(guess, camera.Direction);
            guide_finish(g, motion, specular_only, front_specular);
            if (nonlinear && params.history_frames != 0 &&
                any(camera.Origin != params.previous_camera.origin.xyz)) {
                GuideTarget target = {hit.endpoint.position, hit.endpoint.normal,
                                      uint2(hit.instance, hit.quad), chain, count};
                guide_motion(target, guess, initial_ior, force_reflection, specular_only);
            }
            return;
        }
        if (count + 1 == MAX_BOUNCES)
            return;
        b = guide_boundary(hit, false);
        float eta;
        let next = guide_direction(ray.Direction, b, incident, eta);
        if (!guide_side(ray.Direction, next, b, eta))
            return;
        if (eta == 0.)
            guide_reflect(unfold, b);
        nonlinear = nonlinear || (eta != 0. && eta != 1.) ||
                    (any(b.optical != b.point.normal) && any(b.optical != -b.point.normal));
        chain = guide_hash(chain, b.identity, eta);
        ray.Origin = pt::offset_origin(hit.endpoint, next);
        ray.Direction = next;
    }
}
[shader("raygeneration")] func raygen_main() {
    let ray = camera_ray(params.camera, 0.5 + params.rr_jitter);
    var first : MaterialHit = {};
    trace_material(ray, first);
    let pixel = DispatchRaysIndex().xy;
    if (params.view_fog_enabled != 0)
        store_fog_depth(params.view_fog, pixel.y * DispatchRaysDimensions().x + pixel.x,
                        FogDepth(first.distance, first.status == PathStatus.Miss));
    let incident = params.camera.origin.w != 0. ? 1.333 : 1.;
    let front = rr_primary(first, ray, incident);
    rr_store(pixel, front);
    if (first.status == PathStatus.Miss)
        return;
    let glass = first.status == PathStatus.Dielectric;
    let mirror = guide_mirror(first);
    var boundary = guide_boundary(first, false);
    var medium = incident;
    float eta;
    guide_direction(ray.Direction, boundary, medium, eta);
    let shared = (glass || mirror) && eta == 0.;
    let separate = !shared && any(front.specular > 0.) && params.history_frames != 0;
    if (glass || mirror)
        optical_path(boundary, incident, false, false, glass && !shared ? front.specular.x : -1.);
    if (separate) {
        boundary.ior = 0.;
        optical_path(boundary, incident, true, true, -1.);
    }
}
