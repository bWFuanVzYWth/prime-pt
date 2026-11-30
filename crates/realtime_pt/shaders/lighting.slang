module lighting;

import math;

namespace lighting {
public static const float FAR_DISTANCE = 1e6;

// 当前唯一的可采样光源是太阳。distance 同时给出阴影段的上界。
public struct LightSample {
    public float3 direction;
    public float distance;

    public func irradiance() -> float3 {
        return float3(math::PI);
    }
};

public func sample_sun(float3 direction) -> LightSample {
    return {direction, FAR_DISTANCE};
}

public func sky_radiance(float3 direction, float sun_height) -> float3 {
    return direction.y > 0. ? float3(0.12 * saturate(sun_height * 8.)) : float3(0.);
}
} // namespace lighting
