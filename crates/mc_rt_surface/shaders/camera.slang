module camera;

public struct Camera {
    public float4 origin, forward, right, up;
};
public func camera_ray(camera : Camera, subpixel : float2 = float2(0.5)) -> RayDesc {
    uint2 pixel = DispatchRaysIndex().xy;
    float2 ndc = ((float2(pixel) + subpixel) / DispatchRaysDimensions().xy) * 2 - 1;
    RayDesc ray = {camera.origin.xyz, 0.0001,
                   normalize(camera.forward.xyz + ndc.x * camera.right.xyz - ndc.y * camera.up.xyz),
                   1e6};
    return ray;
}
