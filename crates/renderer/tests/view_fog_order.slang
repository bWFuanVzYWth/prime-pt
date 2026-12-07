import view_fog_packet;
import spectrum_packet;
struct Probe {
    float4 prefix[20];
    float2 jitter;
    uint4 *records;
};
[[vk::binding(5, 0)]] ConstantBuffer<Probe> probe;
[[vk::binding(1, 0)]] [[vk::image_format("rgba32f")]] RWTexture2D<float4> output;
[shader("raygeneration")] func raygen_main() {
    let pixel = DispatchRaysIndex().xy;
    let fog = load_fog_packet(probe.records, pixel.y * DispatchRaysDimensions().x + pixel.x);
    // 近场接收面有消光；水下必须发布恒等输运。
    output[pixel] = float4(any(fog.transmission < 1.) ? 1. : 0., 0., 0., 1.);
}
