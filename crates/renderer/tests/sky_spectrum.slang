[[vk::binding(1, 0)]] [[vk::image_format("rgba32f")]] RWTexture2D<float4> film;
struct Args {
    float4 *pixels;
    uint row, column;
};
[[vk::binding(5, 0)]] ConstantBuffer<Args> args;
[shader("raygeneration")] void raygen_main() {
    film[uint2(0, 0)] = args.pixels[args.row * 256u + args.column];
} struct Hit {
    float unused;
};
[shader("miss")] void miss_main(inout Hit hit) {
}[shader("closesthit")] void closest_hit_main(inout Hit hit,
                                              BuiltInTriangleIntersectionAttributes a) {
}
