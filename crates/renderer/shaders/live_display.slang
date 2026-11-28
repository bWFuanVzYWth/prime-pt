[[vk::binding(1, 0)]] [[vk::image_format("rgba32f")]] RWTexture2D<float4> hits;
[[vk::binding(2, 0)]] [[vk::image_format("rgba8")]] RWTexture2D<float4> display;
[numthreads(8, 8, 1)] void display_main(uint3 id : SV_DispatchThreadID) {
    uint w, h;
    display.GetDimensions(w, h);
    // Minecraft 主颜色附件的行序与离屏首命中图相反。
    if (id.x < w && id.y < h)
        display[id.xy] = float4(hits[uint2(id.x, h - 1u - id.y)].rgb, 1);
}
