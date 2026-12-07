import hwss;
import atmosphere_spectrum;
import spectrum_packet;
import visible_wavelengths;
#include "spectrum_config.slangh"
[[vk::binding(1, 0)]] [[vk::image_format("rgba32f")]] RWTexture2D<float4> film;
struct Args {
    uint4 control;
    atmosphere::Spectrum solar;
};
[[vk::binding(5, 0)]] ConstantBuffer<Args> args;
[shader("raygeneration")] void raygen_main() {
    let p = DispatchRaysIndex().xy;
    let dims = DispatchRaysDimensions().xy;
    let index = p.y * dims.x + p.x;
    let hero = SPECTRAL_STRATEGY == 2 ? index % SPECTRAL_CHANNELS : 0u;
    let sample_u = (float(index) + 0.5) / float(dims.x * dims.y);
    let nm = spectral::wavelengths(sample_u, hero);
    if (args.control.x == 8) {
        float error = 0.;
#if SPECTRAL_STRATEGY == 1
#define F(i)                                                                                       \
    {                                                                                              \
        let up = frac(sample_u + float(i) / float(SPECTRAL_CHANNELS));                             \
        let old_pdf = color::spectrum::visible_wavelength_pdf(packet_lane(nm, i));                 \
        error = max(error, abs(color::spectrum::visible_sample_pdf(up) / old_pdf - 1.));           \
    }
        PACKET_EACH(F)
#undef F
#endif
        film[p] = float4(error, 0., 0., 1.);
        return;
    }
    let power = args.control.x == 2   ? SpectralPacket(1.)
                : args.control.x == 3 ? spectral::emission(float3(1.), nm)
                                      : spectral::native_spectrum(args.solar, nm);
    var spectrum = power;
    if (args.control.x >= 5) {
#define F(i)                                                                                       \
    {                                                                                              \
        let w = packet_lane(nm, i);                                                                \
        let blue = pow(550. / w, 4.);                                                              \
        packet_set(spectrum, i,                                                                    \
                   args.control.x == 5   ? blue                                                    \
                   : args.control.x == 6 ? 1. / (1. + exp(-(w - 570.) / 12.))                      \
                                         : exp(-4. * blue));                                       \
    }
        PACKET_EACH(F)
#undef F
    }
    film[p] = float4(
        spectral::sampled_to_linear_bt709(spectrum / float(SPECTRAL_CHANNELS), nm, sample_u, hero),
        1.);
} struct Hit {
    float unused;
};
[shader("miss")] void miss_main(inout Hit hit) {
}[shader("closesthit")] void closest_hit_main(inout Hit hit,
                                              BuiltInTriangleIntersectionAttributes a) {
}
