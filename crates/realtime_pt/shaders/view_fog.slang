import atmosphere_volume;
import atmosphere_parameters;
import atmosphere_sampling;

[[vk::binding(25, 0)]] ConstantBuffer<atmosphere::Params> fog_parameters[2];
[[vk::binding(26, 0)]] StructuredBuffer<float4> fog_medium[2];
[[vk::binding(27, 0)]] Texture2D<float4> fog_tau[2];
[[vk::binding(28, 0)]] Texture3D<float4> fog_source[2];
[[vk::binding(29, 0)]] Texture2D<float4> fog_mean[2];
[[vk::binding(30, 0)]] Texture2D<float4> fog_high[2];
[[vk::binding(31, 0)]] SamplerState fog_sampler;

// 视线段限于近场 1024 m；主天空已包含远场完整散射，未加载场景的远端不再发射遮挡查询。
static const float VIEW_FOG_RANGE_KM = 1.024;
[shader("raygeneration")] func raygen_main() {
    if (params.view_fog_enabled == 0)
        return;
    let pixel = DispatchRaysIndex().xy;
    let index = pixel.y * DispatchRaysDimensions().x + pixel.x;
    atmosphere::ViewFog result = {};
    if (params.air.sky_scale == 0. || params.camera.origin.w != 0.) {
        atmosphere::store_view_fog(params.view_fog, index, result);
        return;
    }
    let sampler = path_sampler();
#if RR_COLOR
    let ray = camera_ray(params.camera, 0.5 + params.rr_jitter);
#else
    let ray = camera_ray(params.camera, sampler.sample_2d(CAMERA_JITTER));
#endif
#if RR_COLOR
    let depth = atmosphere::load_view_depth(params.view_fog, index);
#else
    var hit : MaterialHit = {};
    trace_material(ray, hit);
    let depth = atmosphere::ViewDepth(hit.distance, hit.status == PathStatus.Miss);
#endif
    let sky = depth.sky;
    let p = fog_parameters[0];
    let interval =
        atmosphere::view_interval(p, ray.Direction, min(VIEW_FOG_RANGE_KM, depth.distance * 0.001));
    result.sky = sky;
    if (interval.end <= interval.entry) {
        atmosphere::store_view_fog(params.view_fog, index, result);
        return;
    }
    let u = clamp(sampler.sample_1d(0x40000003u), 1e-6, 1. - 1e-6);
    let distance = lerp(interval.entry, interval.end, u);
    let origin = ray.Origin + ray.Direction * (distance * 1000.);
    var visibility = 0.;
    let h = atmosphere::height_at(p, p.observer_height_km, ray.Direction.y, distance);
    let sun_mu = ((p.planet_radius_km + p.observer_height_km) * params.sun.y +
                  dot(ray.Direction, params.sun) * distance) /
                 (p.planet_radius_km + h);
    if (!atmosphere::ground(p, h, sun_mu)) {
        var shadow : MaterialHit = {PathStatus.Shadow};
        RayDesc sun_ray = {origin, 0.0001, params.sun, 1e6};
        TraceRay(scene,
                 SURFACE_RAY_FLAGS | RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH |
                     RAY_FLAG_SKIP_CLOSEST_HIT_SHADER,
                 0xff, 0, 1, 0, sun_ray, shadow);
        visibility = shadow.status == PathStatus.Miss ? 1. : 0.;
    }
    // 未遮挡天空无需再次读取光学深度或源项，原有 SkyView 已含完整路径积分。
    if (sky && visibility == 1.) {
        atmosphere::store_view_fog(params.view_fog, index, result);
        return;
    }
    [unroll] for (uint group = 0; group < 2; ++group) {
        atmosphere::VolumeField field = {
            fog_parameters[group], fog_medium[group], fog_tau[group], fog_source[group],
            fog_mean[group],       fog_high[group],   fog_sampler};
        let transport =
            field.view_transport(ray.Direction, params.sun, interval, u, visibility, sky);
        if (group == 0) {
            result.light.low = transport.light * params.air.sky_scale;
            result.tau.low = transport.tau;
        } else {
            result.light.high = transport.light * params.air.sky_scale;
            result.tau.high = transport.tau;
        }
    }
    atmosphere::store_view_fog(params.view_fog, index, result);
}
