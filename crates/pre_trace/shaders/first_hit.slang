#if HOST_ATLAS
[[vk::binding(6, 0)]] Texture2D<float4> blockAtlas;
#endif
[[vk::binding(0, 0)]] RaytracingAccelerationStructure scene;
[[vk::binding(1, 0)]] [[vk::image_format("rgba32f")]] RWTexture2D<float4> film;
[[vk::binding(3, 0)]] StructuredBuffer<float4> vertices;
[[vk::binding(4, 0)]] ByteAddressBuffer data;
struct Params {
    float4 origin, forward, right, up, sun;
    uint4 view;
};
[[vk::binding(5, 0)]] ConstantBuffer<Params> params;

struct Hit {
    uint instance, primitive;
    float2 bary;
    float t;
};
static const uint MISS = 0xffffffff;
[shader("miss")] void miss_main(inout Hit hit) { hit.primitive = MISS; }

    [shader("closesthit")] void closest_hit_main(inout Hit hit,
                                                 BuiltInTriangleIntersectionAttributes attr) {
    hit.instance = InstanceID();
    hit.primitive = PrimitiveIndex();
    hit.bary = attr.barycentrics;
    hit.t = RayTCurrent();
}

// 源自旧 Prime PT 的 mod_coverage.slang：012/023 两种重心 UV、sprite 边界与 alpha ≥ 0.5。
struct Surface {
    uint quad, material, flags;
    float2 uv;
    uint texel;
};
Surface surface(uint instance, uint primitive, float2 bary) {
    Surface s;
    s.quad = data.Load(20 + 4 * instance) + (primitive >> 1);
    uint q = data.Load(0) + 48 * s.quad;
    float4 ab = asfloat(data.Load4(q));
    float4 cd = asfloat(data.Load4(q + 16));
    bool second = (primitive & 1) != 0;
    s.uv = (1 - bary.x - bary.y) * ab.xy + bary.x * (second ? cd.xy : ab.zw) +
           bary.y * (second ? cd.zw : cd.xy);
    s.material = data.Load(q + 44);
    uint m = data.Load(4) + 112 * s.material;
    s.flags = data.Load(m + 72);
    float4 bounds = asfloat(data.Load4(m + 80));
    int2 size = int2(data.Load2(12));
    int2 lo = clamp(int2(floor(bounds.xy * size)), 0, size - 1);
    int2 hi = clamp(int2(ceil(bounds.zw * size)) - 1, lo, size - 1);
    int2 p = clamp(int2(floor(s.uv * size)), lo, hi);
#if HOST_ATLAS
    uint4 rgba = uint4(round(saturate(blockAtlas.Load(int3(p, 0))) * 255.0));
    s.texel = rgba.x | (rgba.y << 8) | (rgba.z << 16) | (rgba.w << 24);
#else
    s.texel = data.Load(data.Load(8) + 4 * (p.y * size.x + p.x));
#endif
    return s;
}

[shader("anyhit")] void any_hit_main(inout Hit hit, BuiltInTriangleIntersectionAttributes attr) {
    Surface s = surface(InstanceID(), PrimitiveIndex(), attr.barycentrics);
    if (((s.flags & 32) != 0 && HitKind() != 0xfe) || ((s.flags & 8) != 0 && (s.texel >> 24) < 128))
        IgnoreHit();
}

float3 rgb(uint x) {
    return float3(x & 255, (x >> 8) & 255, (x >> 16) & 255) / 255.;
}
float3 id_color(uint id) {
    return rgb((id + 1) * 2654435761u);
}

[shader("raygeneration")] void raygen_main() {
    uint2 pixel = DispatchRaysIndex().xy;
    float2 ndc = ((float2(pixel) + 0.5) / DispatchRaysDimensions().xy) * 2 - 1;
    RayDesc ray = {params.origin.xyz, 0.0001,
                   normalize(params.forward.xyz + ndc.x * params.right.xyz - ndc.y * params.up.xyz),
                   1e6};
    Hit hit = {};
    TraceRay(scene, RAY_FLAG_NONE, 255, 0, 0, 0, ray, hit);
    float4 result = 0;
    if (hit.primitive != MISS) {
        Surface s = surface(hit.instance, hit.primitive, hit.bary);
        uint a = 6 * s.quad + 3 * (hit.primitive & 1);
        float3 normal = normalize(
            cross(vertices[a + 1].xyz - vertices[a].xyz, vertices[a + 2].xyz - vertices[a].xyz));
        float3 color = rgb(s.texel);
        switch (params.view.x) {
        case 1:
            color = id_color(hit.instance);
            break;
        case 2:
            color = id_color(s.material);
            break;
        case 3:
            color = float3(s.uv, 0);
            break;
        case 4:
            color = normal * 0.5 + 0.5;
            break;
        case 5: {
            if (dot(params.sun.xyz, params.sun.xyz) == 0) {
                color = 0;
                break;
            }
            // 固定 TMin 是场景尺度相关的近似，此处没有按三角形重建误差计算偏移。
            RayDesc shadow = {ray.Origin + hit.t * ray.Direction, 0.001, normalize(params.sun.xyz),
                              1e6};
            Hit occluder = {};
            TraceRay(scene, RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH, 255, 0, 0, 0, shadow,
                     occluder);
            color = occluder.primitive == MISS ? 1 : 0;
            break;
        }
        case 7:
            color *= asfloat(data.Load3(data.Load(0) + 48 * s.quad + 32));
            break;
        case 6:
            color = float3(hit.instance, s.material, hit.primitive);
            break;
        }
        result = float4(color, hit.t);
    }
    film[pixel] = result;
}
