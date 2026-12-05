import atmosphere_view_fog;
struct Probe {
    float4 prefix[20];
    float2 jitter;
    uint4 *records;
};
[[vk::binding(5, 0)]] ConstantBuffer<Probe> probe;
[[vk::binding(1, 0)]] [[vk::image_format("rgba32f")]] RWTexture2D<float4> output;
[shader("raygeneration")] func raygen_main() {
    let pixel = DispatchRaysIndex().xy;
    let fog =
        atmosphere::load_view_fog(probe.records, pixel.y * DispatchRaysDimensions().x + pixel.x);
    output[pixel] = float4(float(fog.sky), fog.tau.low.x, fog.light.low.x, 1.);
}
