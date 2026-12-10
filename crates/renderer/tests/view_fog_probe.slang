import atmosphere_volume;
import atmosphere_parameters;
import atmosphere_view_fog;
import atmosphere_spectrum;
import atmosphere_spectrum_nodes;
[[vk::binding(25, 0)]] ConstantBuffer<atmosphere::Params> models[1];
[[vk::binding(26, 0)]] StructuredBuffer<float4> medium[1];
[[vk::binding(27, 0)]] Texture2D<float4> optical[1];
[[vk::binding(28, 0)]] Texture3D<float4> source[1];
[[vk::binding(29, 0)]] Texture2D<float4> mean[1];
[[vk::binding(30, 0)]] Texture2D<float4> high[1];
[[vk::binding(31, 0)]] SamplerState linear_sampler;
[[vk::binding(1, 0)]] [[vk::image_format("rgba32f")]] RWTexture2D<float4> output;
struct Probe {
    uint4 *scratch;
    uint2 padding;
};
[[vk::binding(5, 0)]] ConstantBuffer<Probe> probe;

[shader("raygeneration")] func raygen_main() {
    let pixel = DispatchRaysIndex().xy;
    let mode = pixel.x % 25;
    [unroll] for (uint group = 0; group < 1; ++group) {
        if (pixel.x / 25 != group)
            continue;
        atmosphere::VolumeField field = {models[group], medium[group], optical[group],
                                         source[group], mean[group],   high[group],
                                         linear_sampler};
        let h = field.p.observer_height_km;
        let profile = field.medium_profile_interval(h);
        let direct_phase = 3. / (16. * 3.141592653589793);
        float4 phases[5];
        phases[0] = float4(direct_phase);
        let phase = field.phase_interval(0.);
        [unroll] for (uint i = 0; i < 4; ++i) phases[i + 1] = field.tabulated_phase(phase, i);
        let coefficients = field.scattering_source_coefficients<true>(h, profile, phases);
        float4 value = 0.;
        if (mode == 0)
            value = field.extinction_at_interval(profile);
        if (mode == 1)
            value = coefficients.solar_phase_weighted * field.solar_transmittance(h, 1.) *
                    field.p.solar_irradiance_spectrum;
        if (mode == 2) {
            let power = field.phase_power(0.);
            value = field.indirect(
                h, 0., 1., atmosphere::IndirectRayGeometry(0., 1., field.phase_coord(0., power)),
                coefficients.rayleigh_scattering, coefficients.normalization_scattering);
        }
        if (mode >= 3 && mode <= 6) {
            [loop] for (uint i = 0; i < 128; ++i) {
                let t = field.view_transport(
                    float3(1, 0, 0), float3(0, 1, 0), atmosphere::ViewInterval(0., 0.01),
                    (float(i) + 0.5) / 128., (mode == 3 || mode == 6) ? 1. : 0., mode >= 5);
                value += t.light / 128.;
            }
        }
        if (mode == 7)
            value = field
                        .view_transport(float3(1, 0, 0), float3(0, 1, 0),
                                        atmosphere::ViewInterval(0., 0.01), 0.37, 0., false)
                        .tau;
        if (mode == 8) {
            atmosphere::ViewFog record = {};
            record.sky = true;
            record.light = {float4(0.01, 0.1, 1, 10)};
            record.tau = {float4(0.125, 0.25, 0.5, 1)};
            atmosphere::store_view_fog(probe.scratch, pixel.x, record);
            let restored = atmosphere::load_view_fog(probe.scratch, pixel.x);
            value = restored.sky ? restored.tau.low : float4(-1);
        }
        if (mode == 9 || mode == 10) {
            var p = field.p;
            p.observer_height_km = p.atmosphere_height_km + 20.;
            let interval = atmosphere::view_interval(p, float3(0, -1, 0), mode == 9 ? 25. : 10.);
            value = float4(interval.entry, interval.end, 0., 1.);
        }
        if (mode >= 11 && mode <= 23) {
            static const float scales[6] = {1., 2e-8, 1e-12, 1e-24, 1e-36, 1e12};
            let scale = mode == 23 ? 2e-8 : scales[(mode - 11) / 2];
            atmosphere::ViewFog record = {};
            record.light = {scale * (mode != 23 && (mode - 11) % 2 == 0
                                         ? float4(0.025, 0.05, 0.1, 0.2)
                                         : float4(0.25, 0.5, 1., 2.))};
            atmosphere::store_view_fog(probe.scratch, pixel.x, record);
            let decoded = atmosphere::load_view_fog(probe.scratch, pixel.x);
            value = decoded.light.low;
            if (mode == 23) {
                value = float4(atmosphere::interpolate_spectrum(decoded.light, 670.),
                               atmosphere::interpolate_spectrum(decoded.light, 720.),
                               atmosphere::interpolate_spectrum(decoded.light, 780.),
                               atmosphere::interpolate_spectrum(decoded.light, 830.));
            }
        }
        if (mode == 24) {
            atmosphere::Spectrum zeros = {float4(0., 0., 0., 6e-8)};
            value = float4(atmosphere::interpolate_spectrum(zeros, 830.),
                           atmosphere::interpolate_spectrum(zeros, 360.),
                           atmosphere::interpolate_spectrum(zeros, SPECTRAL_NODES_NM[2]),
                           atmosphere::interpolate_spectrum(zeros, SPECTRAL_NODES_NM[3]));
        }
        output[pixel] = value;
    }
} struct Hit {
    uint value;
};
[shader("miss")] func miss_main(inout Hit hit) {}[shader("closesthit")] func
    closest_hit_main(inout Hit hit, BuiltInTriangleIntersectionAttributes attr) {
}
