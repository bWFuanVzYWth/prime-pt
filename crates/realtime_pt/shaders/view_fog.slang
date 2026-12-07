import atmosphere_volume;
import atmosphere_parameters;
import atmosphere_sampling;
import atmosphere_view_fog;
import atmosphere_spectrum;

[[vk::binding(25, 0)]] ConstantBuffer<atmosphere::Params> fog_parameters[2];
[[vk::binding(26, 0)]] StructuredBuffer<float4> fog_medium[2];
[[vk::binding(27, 0)]] Texture2D<float4> fog_tau[2];
[[vk::binding(28, 0)]] Texture3D<float4> fog_source[2];
[[vk::binding(29, 0)]] Texture2D<float4> fog_mean[2];
[[vk::binding(30, 0)]] Texture2D<float4> fog_high[2];
[[vk::binding(31, 0)]] SamplerState fog_sampler;

// 视线段限于近场 1024 m；主天空已包含远场完整散射，未加载场景的远端不再发射遮挡查询。
static const float VIEW_FOG_RANGE_KM = 1.024;
// 八波段物理解只在 Fog 内存活。发布时投影到与 PT 完全相同的波长样本。
func publish_view_transport(uint index, atmosphere::ViewFog transport) {
    FogPacket result = {SpectralPacket(1.), SpectralPacket(0.)};
#if SPECTRAL_SAMPLES_PER_DISPATCH == 1
    if (any(transport.tau.low > 0.) || any(transport.tau.high > 0.) ||
        any(transport.light.low > 0.) || any(transport.light.high > 0.)) {
        let sample = wavelength_sample(path_sampler());
        let nm = spectral::wavelengths(sample.u, sample.hero);
        spectral::project_atmosphere_transport(transport.light, transport.tau, nm,
                                               result.transmission, result.light);
        result.light = result.light * ((transport.sky ? -1. : 1.) / float(SPECTRAL_CHANNELS));
    }
#endif
    store_fog_packet(params.view_fog, index, result);
}
func evaluate_view_transport(uint2 pixel, uint index) -> atmosphere::ViewFog {
    atmosphere::ViewFog result = {};
    if (params.air.sky_scale == 0. || params.camera.origin.w != 0.) {
        return result;
    }
    let sampler = path_sampler();
#if RR_COLOR
    let ray = camera_ray(params.camera, 0.5 + params.rr_jitter);
#else
    let ray = camera_ray(params.camera, sampler.sample_2d(CAMERA_JITTER));
#endif
#if RR_COLOR
    let depth = load_fog_depth(params.view_fog, index);
#else
    var hit : MaterialHit = {};
    trace_material(ray, hit);
    let depth = FogDepth(hit.distance, hit.status == PathStatus.Miss);
#endif
    let sky = depth.sky;
    let p = fog_parameters[0];
    let interval =
        atmosphere::view_interval(p, ray.Direction, min(VIEW_FOG_RANGE_KM, depth.distance * 0.001));
    result.sky = sky;
    if (interval.end <= interval.entry) {
        return result;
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
        return result;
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
    return result;
}
[shader("raygeneration")] func raygen_main() {
    if (params.view_fog_enabled == 0)
        return;
    let pixel = DispatchRaysIndex().xy;
    let index = pixel.y * DispatchRaysDimensions().x + pixel.x;
    // 合并所有提前返回之后只投影一次，避免内联器按出口复制整份光谱插值。
    let transport = evaluate_view_transport(pixel, index);
    publish_view_transport(index, transport);
}
