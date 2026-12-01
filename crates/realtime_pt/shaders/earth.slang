module earth;
import math;
import atmosphere_sampling;

public struct Air {
    public uint2 *sky;
    public float4 *phase;
    public uint2 slices;
    public float2 blend;
    public float4 settings, irradiance, solar_rgb, solar_spectrum, extinction;
    public float4 scattering[5];
    public float4 matrix[4];

    public func rgb(float4 spectrum) -> float3 {
        return spectrum.x * matrix[0].xyz + spectrum.y * matrix[1].xyz +
               spectrum.z * matrix[2].xyz + spectrum.w * matrix[3].xyz;
    }
    func log_pixel(uint i) -> float3 {
        let pair = sky[i];
        return float3(unpackHalf2x16ToFloat(pair.x), unpackHalf2x16ToFloat(pair.y).x);
    }
    func chart(uint slice, uint offset, float2 f) -> float3 {
        let i = slice * (64 * 32 * 3) + offset;
        return lerp(lerp(log_pixel(i), log_pixel(i + 1), f.x),
                    lerp(log_pixel(i + 64), log_pixel(i + 65), f.x), f.y);
    }
    public func background(float3 dir, float3 sun) -> float3 {
        if (settings.y == 0.)
            return 0.;
        let e = asin(clamp(dir.y, -1., 1.));
        let cp = dot(dir.xz, sun.xz) / max(length(dir.xz) * length(sun.xz), 1e-15);
        let x = 63. * sqrt(sqrt(saturate(0.5 * (1. - cp))));
        let h = settings.x;
        uint band;
        float v;
        if (e >= 0.) {
            band = 1;
            v = sqrt(saturate(e / (0.5 * math::PI)));
        } else if (e >= h) {
            band = 0;
            v = saturate((e - h) / (-h));
        } else {
            band = 2;
            v = 1. - sqrt(saturate((h - e) / (0.5 * math::PI + h)));
        }
        let coord = float2(x, 31. * v);
        let ij = min(uint2(coord), uint2(62, 30));
        let f = coord - float2(ij);
        let offset = (band * 32 + ij.y) * 64 + ij.x;
        let i = slices.x;
        return settings.y * exp(lerp(lerp(chart(i, offset, f), chart(i + 1, offset, f), blend.y),
                                     lerp(chart(i + slices.y, offset, f),
                                          chart(i + slices.y + 1, offset, f), blend.y),
                                     blend.x));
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
