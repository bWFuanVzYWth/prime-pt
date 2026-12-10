import hwss;
import atmosphere_spectrum;
import visible_wavelengths;
import spectrum_packet;
#include "spectrum_config.slangh"
[[vk::binding(1, 0)]] [[vk::image_format("rgba32f")]] RWTexture2D<float4> film;
struct Args {
    uint4 control;
    atmosphere::Spectrum solar;
};
[[vk::binding(5, 0)]] ConstantBuffer<Args> args;
[shader("raygeneration")] void raygen_main() {
    let pixel = DispatchRaysIndex().xy;
    let size = DispatchRaysDimensions().xy;
    let index = pixel.y * size.x + pixel.x;
    let nm =
        spectral::wavelengths((float(index) + asfloat(args.control.y)) / float(size.x * size.y));
    if (args.control.x <= 1) {
        float3 result = 0.;
        for (uint k = 0; k < 3; ++k) {
            if (args.control.z + k >= SPECTRAL_CHANNELS)
                continue;
            let wavelength = packet_lane(nm, args.control.z + k);
            result[k] = args.control.x == 0 ? wavelength
                                            : color::spectrum::visible_wavelength_pdf(wavelength);
        }
        // 不传 -D，连同生产默认通道数一起验证。
        film[pixel] = float4(result, float(SPECTRAL_CHANNELS));
    } else {
        let power = args.control.x == 2   ? SpectralPacket(1.)
                    : args.control.x == 3 ? spectral::emission(float3(1.), nm)
                    : args.control.x == 5 ? spectral::emission(float3(0.01), nm)
                                          : spectral::native_spectrum(args.solar, nm);
        film[pixel] = float4(spectral::to_linear_bt709(power / float(SPECTRAL_CHANNELS), nm), 1.);
    }
} struct Hit {
    float unused;
};
[shader("miss")] void miss_main(inout Hit hit) {
}[shader("closesthit")] void closest_hit_main(inout Hit hit,
                                              BuiltInTriangleIntersectionAttributes attr) {
}
