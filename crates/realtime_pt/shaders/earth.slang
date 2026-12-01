module earth;
import math;
import atmosphere_sampling;
import atmosphere_parameters;

public struct SkyRows : atmosphere::ISkyMapping {
    public float4 *data;
    public func row(uint i) -> float4 {
        return data[i];
    }
};
public struct SkyPixels : atmosphere::ISkyPixels {
    public float4 *data;
    public func pixel(int3 loc) -> float4 {
        return data[uint(loc.y) * 256 + uint(loc.x)];
    }
};
public struct Air {
    public float4 *sky;
    public float4 *phase;
    public atmosphere::Params *parameters;
    public float4 *mapping;
    public float4 settings, irradiance, solar_rgb, solar_spectrum, extinction;
    public float4 scattering[5];
    public float4 matrix[4];

    public func rgb(float4 spectrum) -> float3 {
        return spectrum.x * matrix[0].xyz + spectrum.y * matrix[1].xyz +
               spectrum.z * matrix[2].xyz + spectrum.w * matrix[3].xyz;
    }
    public func background(float3 dir, float3 sun) -> float3 {
        if (settings.y == 0.)
            return 0.;
        // SkyView 的局部太阳方位为 +Z，绕天顶旋转不改变散射场。
        let horizontal = length(sun.xz);
        let axis = horizontal > 0. ? sun.xz / horizontal : float2(0., 1.);
        let local = float3(dot(dir.xz, float2(axis.y, -axis.x)), dir.y, dot(dir.xz, axis));
        SkyRows rows = {mapping};
        SkyPixels pixels = {sky};
        return settings.y * atmosphere::mapped_sky(*parameters, rows, pixels, local);
    }
    public func source(float cosine) -> float4 {
        let x = clamp(pow(saturate(0.5 * (1. - cosine)), 1. / 3.) * 1024. - 0.5, 0., 1023.);
        let i = min(uint(x), 1022u);
        var sigma = scattering[0] * (3. / (16. * math::PI) * (1. + cosine * cosine));
        [unroll] for (uint j = 0; j < 4; ++j) {
            let k = j * 1024 + i;
            sigma += scattering[j + 1] * lerp(phase[k], phase[k + 1], x - float(i));
        }
        return sigma;
    }
    public func transmission(float4 t) -> float3 {
        return saturate(rgb(t * solar_spectrum) / max(rgb(solar_spectrum), 1e-12));
    }
};
