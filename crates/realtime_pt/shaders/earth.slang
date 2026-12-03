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
    public atmosphere::Params *parameters;
    public float4 *mapping;
    public float sky_scale, horizon;
    public float4 disk;

    public func background(float3 dir, float3 sun) -> float3 {
        if (sky_scale == 0.)
            return dir.y > 0. ? float3(0.12 * saturate(sun.y * 8.)) : float3(0.);
        // SkyView 的局部太阳方位为 +Z，绕天顶旋转不改变散射场。
        let horizontal = length(sun.xz);
        let axis = horizontal > 0. ? sun.xz / horizontal : float2(0., 1.);
        let local = float3(dot(dir.xz, float2(axis.y, -axis.x)), dir.y, dot(dir.xz, axis));
        SkyRows rows = {mapping};
        SkyPixels pixels = {sky};
        return sky_scale * atmosphere::mapped_sky(*parameters, rows, pixels, local);
    }
};
