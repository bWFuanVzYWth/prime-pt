#define VIEW_FOG_PASS 1
#define raygen_main production_raygen_main
#include "path_trace.slang"
#undef raygen_main
import atmosphere_spectrum_nodes;
import rgb_spectrum;

// 冻结的旧插值数学；与生产的新固定选择/共享区间实现独立。
func reference_interpolate(atmosphere::Spectrum values, float nm) -> float {
    if (!any(values.low > 0.))
        return 0.;
    uint k = 0;
    [unroll] for (uint i = 1; i < 3; ++i) k += uint(nm >= SPECTRAL_NODES_NM[i]);
    let a = SPECTRAL_NODES_NM[k];
    let t = log(nm / a) / log(SPECTRAL_NODES_NM[k + 1u] / a);
    let left = values.low[k];
    let right = values.low[k + 1u];
    if (left <= 0. || right <= 0.)
        return max(lerp(left, right, t), 0.);
    return exp(lerp(log(max(left, 1.17549435e-38)), log(max(right, 1.17549435e-38)), t));
}
// 与生产模块绑定相同资源，但参考实现不调用其连续谱投影。
[[vk::binding(22, 0)]] StructuredBuffer<float4> reference_observer;
[[vk::binding(23, 0)]] SamplerState reference_sampler;
[[vk::binding(24, 0)]] Texture2D<float4> reference_lookup;
func reference_native(atmosphere::Spectrum value, SpectralPacket nm) -> SpectralPacket {
    atmosphere::Spectrum transfer = {value.low / reference_observer[472]};
    uint width, height;
    reference_lookup.GetDimensions(width, height);
    let scale = reference_observer[471].x * reference_observer[471].y;
    SpectralPacket result = SpectralPacket(0.);
#define F(i)                                                                                       \
    {                                                                                              \
        let wavelength = packet_lane(nm, i);                                                       \
        let d65 =                                                                                  \
            reference_lookup                                                                       \
                .SampleLevel(reference_sampler,                                                    \
                             float2((clamp(wavelength - 360., 0., 470.) + 0.5) / float(width),     \
                                    0.5 / float(height)),                                          \
                             0)                                                                    \
                .w;                                                                                \
        packet_set(result, i, reference_interpolate(transfer, wavelength) * d65 * scale);          \
    }
    PACKET_EACH(F)
#undef F
    return result;
}

[shader("raygeneration")] func raygen_main() {
    let pixel = DispatchRaysIndex().xy;
    let index = pixel.y * DispatchRaysDimensions().x + pixel.x;
    atmosphere::ViewFog native = {};
    let scale = pixel.x % 4u == 0 ? 0. : exp2(float(int(pixel.x % 4u) * 12 - 24));
    native.light = {float4(0.1, 0.2, 0.3, 0.4) * scale};
    native.tau = {float4(0., 0.01, 0.02, 0.03)};
    native.sky = (pixel.x & 1u) != 0;
    // 相邻像素和帧使用不同波长，覆盖符号与跨 uint4 的包边界。
    publish_view_transport(index, native);
    let sample = wavelength_sample(path_sampler());
    let nm = spectral::wavelengths(sample.u);
    SpectralPacket radiance = SpectralPacket(0.3);
    SpectralPacket transmission = SpectralPacket(1.);
#define F(i)                                                                                       \
    packet_set(transmission, i, exp(-reference_interpolate(native.tau, packet_lane(nm, i))));
    PACKET_EACH(F)
#undef F
    let reference =
        radiance * transmission +
        reference_native(native.light, nm) * ((native.sky ? -1. : 1.) / float(SPECTRAL_CHANNELS));
    let actual = apply_view_fog(radiance);
    float error = 0.;
#define F(i)                                                                                       \
    error = max(error, abs(packet_lane(actual, i) - packet_lane(reference, i)) /                   \
                           max(abs(packet_lane(reference, i)), 1e-7));
    PACKET_EACH(F)
#undef F
    let rgb = pixel.x % 4u == 0   ? float3(0.)
              : pixel.x % 4u == 1 ? float3(0.1, 0.3, 0.8)
              : pixel.x % 4u == 2 ? float3(2., 3., 1.)
                                  : float3(1e-8, 2e-8, 3e-8);
    let distance = 0.125 * exp2(float(pixel.y));
    let actual_t = spectral::transmittance(spectral::unbounded_coefficients(rgb), nm, distance);
    // 旧实现先展开并存储每个波长的消光，再执行 Beer 衰减。
    let coefficient_scale = 2. * max(1e-4, max(rgb.x, max(rgb.y, rgb.z)));
    let polynomial = color::spectrum::reflectance_coefficients(spectral::Lut(),
                                                               saturate(rgb / coefficient_scale));
    float medium_error = 0.;
#define F(i)                                                                                       \
    {                                                                                              \
        let sigma = any(rgb > 0.)                                                                  \
                        ? color::spectrum::evaluate_reflectance(polynomial, packet_lane(nm, i)) *  \
                              coefficient_scale                                                    \
                        : 0.;                                                                      \
        let target = exp(-sigma * distance);                                                       \
        medium_error =                                                                             \
            max(medium_error, abs(packet_lane(actual_t, i) - target) / max(target, 1e-7));         \
    }
    PACKET_EACH(F)
#undef F
    // 用独立实测锚点与半步插值验证水的单位、波长坐标、端点和相机介质分派。
    let sample_id = pixel.x % 5u;
    let wavelength =
        select(sample_id == 0, 360.,
               select(sample_id == 1, 470.,
                      select(sample_id == 2, 632.5, select(sample_id == 3, 730., 830.))));
    let absorption =
        select(sample_id == 0, 0.00106,
               select(sample_id == 1, 0.0103,
                      select(sample_id == 2, 0.2964, select(sample_id == 3, 1.97, 3.22))));
    let water = dielectric::water();
    let transmission_water = spectral::transmittance(medium_extinction(water.xyz, water.w),
                                                     SpectralPacket(wavelength), distance);
    medium_error =
        max(medium_error, abs(packet_lane(transmission_water, 0) - exp(-absorption * distance)));
    film[pixel] = float4(error, float(FOG_PACKET_BLOCKS * 16u), medium_error,
                         float(sizeof(spectral::CoefficientSpectrum)));
}
