module earth;
import spectrum_packet;
import math;
import atmosphere_sampling;
import atmosphere_parameters;
import hwss;
import atmosphere_spectrum;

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
    public float4 *sky_low, *sky_high;
    public atmosphere::Params *parameters;
    public float4 *mapping;
    public float sky_scale, horizon;
    public float2 spectral_padding;
    public atmosphere::Spectrum solar_spectrum;
    public float disk, sun_enabled, simple_sun, reserved;

    /// 只查原生八节点；调用方负责 sky_scale!=0 与连续波长投影。
    public func native_background(float3 dir, float3 sun) -> atmosphere::Spectrum {
        let horizontal = length(sun.xz);
        let axis = horizontal > 0. ? sun.xz / horizontal : float2(0., 1.);
        let local = float3(dot(dir.xz, float2(axis.y, -axis.x)), dir.y, dot(dir.xz, axis));
        SkyRows rows = {mapping};
        SkyPixels low = {sky_low};
        SkyPixels high = {sky_high};
        return {sky_scale * atmosphere::mapped_sky_spectrum(*parameters, rows, low, local),
                sky_scale * atmosphere::mapped_sky_spectrum(*parameters, rows, high, local)};
    }
    /// 直接消费大气原生光谱SkyView和太阳谱；旧回放的均匀灯光才做RGB重建。
    public func background_spectrum(float3 dir, float3 sun, SpectralPacket nm) -> SpectralPacket {
        if (sky_scale == 0.)
            return spectral::emission(dir.y > 0. ? float3(0.12 * saturate(sun.y * 8.)) : float3(0),
                                      nm);
        return spectral::native_spectrum(native_background(dir, sun), nm);
    }
    /// 太阳盘保留八个原生波长，不乘RGB重建的D65。
    public func sun_spectrum(SpectralPacket nm) -> SpectralPacket {
        return sky_scale == 0. ? spectral::emission(float3(simple_sun), nm)
                               : spectral::native_spectrum(solar_spectrum, nm);
    }
};
