#define raygen_main production_raygen_main
#define miss_main production_miss_main
#include "path_trace.slang"
#undef raygen_main
#undef miss_main

// 同一生产求值体，额外返回方向和波长，让参考公式消费实际 miss 输入。
[shader("miss")] void miss_main(inout MaterialHit hit) {
    let actual_nm = environment_wavelengths(hit);
    // 探针场景没有灯面目录。用独立的已知选点校验阴影 payload，再走生产光源谱重建。
    if (hit.status == PathStatus.EmitterShadow) {
        let point = emitter_point(hit);
        let valid = point.primitive == 17 && all(point.bary == float2(0.25, 0.5));
        hit.color = !valid || point.instance > 1 ? float3(10., 5., 1.)
                    : point.instance == 0        ? float3(0.)
                                                 : float3(1.25, 0.05, 10.);
    }
    if (hit.status == PathStatus.Scatter || hit.status == PathStatus.SolarShadow ||
        hit.status == PathStatus.EmitterShadow)
        evaluate_environment(hit);
    hit.color = WorldRayDirection();
    hit.endpoint.offset = packet_lane(actual_nm, 0);
    hit.roughness = packet_lane(actual_nm, 1);
    hit.ior = packet_lane(actual_nm, 2);
#if SPECTRAL_CHANNELS >= 4
    hit.metalness = packet_lane(actual_nm, 3);
#endif
#if SPECTRAL_CHANNELS >= 5
    hit.thin = packet_lane(actual_nm, 4);
#endif
#if SPECTRAL_CHANNELS >= 6
    hit.intensity = packet_lane(actual_nm, 5);
#endif
#if SPECTRAL_CHANNELS >= 7
    hit.area = packet_lane(actual_nm, 6);
#endif
#if SPECTRAL_CHANNELS >= 8
    hit.instance = asuint(packet_lane(actual_nm, 7));
#endif
#if SPECTRAL_CHANNELS >= 9
    hit.quad = asuint(packet_lane(actual_nm, 8));
#endif
    hit.status = PathStatus.Miss;
    hit.distance = RayTCurrent();
}

func returned_wavelengths(MaterialHit hit) -> SpectralPacket {
    let values = float[9](hit.endpoint.offset, hit.roughness, hit.ior, hit.metalness, hit.thin,
                          hit.intensity, hit.area, asfloat(hit.instance), asfloat(hit.quad));
    SpectralPacket result = SpectralPacket(0.);
#define F(i) packet_set(result, i, values[i]);
    PACKET_EACH(F)
#undef F
    return result;
}
// 用旧的内联数学独立计算期望值，验证实际 miss ABI、太阳 MIS 和阴影命中分支。
[shader("raygeneration")] func raygen_main() {
    let pixel = DispatchRaysIndex().xy;
    let mode = pixel.x % 8u;
    let sample = wavelength_sample(path_sampler(params.frame + pixel.x / 8u));
    let nm = spectral::wavelengths(sample.u);
    // 最后一行模拟已由镜面链负责的太阳盘，必须仍能读到完整背景天空。
    let ratio = 0.1 + float(pixel.y);
    let pdf = pixel.y == 3 ? -1. : pixel.y == 0 ? 0. : lighting::sun_pdf() * ratio;
    // 直接用已知密度比核对幂启发式，避免与生产着色器使用同一份 MIS 实现。
    let expected_mis = pdf > 0. ? ratio * ratio / (1. + ratio * ratio) : 1.;
    let direction = mode == 0                ? normalize(float3(1., 0.3, 0.))
                    : mode == 1              ? params.sun
                    : mode == 2              ? normalize(float3(1., -0.3, 0.))
                    : mode == 4 || mode == 7 ? float3(0., 0., 1.)
                                             : float3(0., 1., 0.);
    SpectralPacket expected = SpectralPacket(0.);
    SpectralPacket actual = SpectralPacket(0.);
    float status_error = 0.;
    float wavelength_error = 0.;
    if (mode < 3) {
        var hit : MaterialHit = {PathStatus.Scatter};
        set_environment_query(hit, sample, pdf);
        trace_material(RayDesc(float3(0.), 0., direction, 1e6), hit);
        status_error = hit.status == PathStatus.Miss ? 0. : 1.;
        actual = load_environment(hit);
        let returned_nm = returned_wavelengths(hit);
#define F(i)                                                                                       \
    wavelength_error = max(wavelength_error, abs(packet_lane(returned_nm, i) - packet_lane(nm, i)));
        PACKET_EACH(F)
#undef F
        expected = params.air.background_spectrum(hit.color, params.sun, returned_nm);
        let chord = hit.color - params.sun;
        if (pixel.y != 3 && hit.color.y > params.air.horizon &&
            dot(chord, chord) <= 2. * params.air.disk)
            expected = expected + params.air.sun_spectrum(returned_nm) * expected_mis;
    } else {
        // 使用各通道不同的权重，捕捉几何槽与查询输入重叠或通道串位。
        SpectralPacket beta = SpectralPacket(0.);
#define F(i) packet_set(beta, i, 0.125 * float(i + 1));
        PACKET_EACH(F)
#undef F
        SpectralShadow shadow = {float3(0.), direction, beta, 100.};
        let rgb = pixel.x < 64 ? float3(0.) : float3(1.25, 0.05, 10.);
        lighting::EmitterPoint point = {uint(pixel.x >= 64), 17, float2(0.25, 0.5)};
        actual = mode >= 6 ? visible_emitter(shadow, sample, point)
                           : visible_light(shadow, sample, mode != 5);
        var probe : MaterialHit = {mode >= 6 ? PathStatus.EmitterShadow : PathStatus.SolarShadow};
        set_environment_query(probe, sample);
        store_environment(probe, shadow.contribution);
        set_emitter_point(probe, point);
        TraceRay(scene, RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH | RAY_FLAG_SKIP_CLOSEST_HIT_SHADER,
                 0xff, 0, 1, 0, RayDesc(shadow.origin, 0., direction, shadow.limit), probe);
        let returned_nm = returned_wavelengths(probe);
        if (mode == 3 || mode == 6) {
#define F(i)                                                                                       \
    wavelength_error = max(wavelength_error, abs(packet_lane(returned_nm, i) - packet_lane(nm, i)));
            PACKET_EACH(F)
#undef F
        }
        if (mode == 3)
            expected = beta * params.air.sun_spectrum(returned_nm);
        else if (mode == 5)
            expected = beta;
        else if (mode == 6)
            expected = beta * spectral::emission(rgb, returned_nm);
    }
    float error = 0., worst_expected = 0.;
#define F(i)                                                                                       \
    {                                                                                              \
        let relative = abs(packet_lane(actual, i) - packet_lane(expected, i)) /                    \
                       max(abs(packet_lane(expected, i)), 1e-7);                                   \
        if (relative > error) {                                                                    \
            error = relative;                                                                      \
            worst_expected = packet_lane(expected, i);                                             \
        }                                                                                          \
    }
    PACKET_EACH(F)
#undef F
    film[pixel] = float4(error, status_error, wavelength_error, worst_expected);
}
