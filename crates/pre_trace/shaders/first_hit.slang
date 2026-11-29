#if HOST_ATLAS
[[vk::binding(6, 0)]] Texture2D<float4> blockAtlas;
[[vk::binding(7, 0)]] Texture2D<float4> particleAtlas;
[[vk::binding(8, 0)]] Texture2D<float4> itemAtlas;
[[vk::binding(3, 0)]] ByteAddressBuffer frameData;
struct Skin {
    uint *pixels;
};
float4 sampleAtlas(Texture2D<float4> atlas, float2 uv) {
    uint w, h;
    atlas.GetDimensions(w, h);
    int2 p = clamp(int2(floor(uv * float2(w, h))), 0, int2(w, h) - 1);
    return atlas.Load(int3(p, 0));
}
#endif
[[vk::binding(0, 0)]] RaytracingAccelerationStructure scene;
[[vk::binding(1, 0)]] [[vk::image_format("rgba32f")]] RWTexture2D<float4> film;
#if !HOST_ATLAS
[[vk::binding(3, 0)]] StructuredBuffer<float4> vertices;
#endif
#if HOST_ATLAS
/// terrain::VirtualSection::pack 的列顺序为数量、RGB8/cutout 和 FP32 UV。
struct InstanceGeometry {
    uint *words;
};
[[vk::binding(4, 0)]] StructuredBuffer<InstanceGeometry> geometries;
#else
[[vk::binding(4, 0)]] ByteAddressBuffer data;
#endif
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
#if HOST_ATLAS
    float3 tint;
#endif
    uint texel;
};
Surface surface(uint instance, uint primitive, float2 bary) {
    Surface s = {};
#if HOST_ATLAS
    uint *words = geometries[instance].words;
    uint q = primitive >> 1;
    uint packed = words[1 + q];
    uint *uv = words + 1 + words[0] + 8 * q;
    uint middle = 2 + 2 * (primitive & 1);
    float2 a = asfloat(uint2(uv[0], uv[1]));
    float2 b = asfloat(uint2(uv[middle], uv[middle + 1]));
    float2 c = asfloat(uint2(uv[middle + 2], uv[middle + 3]));
    s.uv = (1 - bary.x - bary.y) * a + bary.x * b + bary.y * c;
    s.tint = float3((packed >> 16) & 255, (packed >> 8) & 255, packed & 255) / 255.;
    s.flags = ((packed >> 24) & 1) * 8;
    uint atlas = 0;
    float alpha = 1;
    Skin skin = {};
    uint3 ranges = frameData.Load3(0);
    uint tint = 0xffffffff;
    if (instance >= ranges.x && instance < ranges.y) {
        uint base = 16 + 24 * (instance - ranges.x);
        uint2 m = frameData.Load2(base);
        float4 rect = asfloat(frameData.Load4(base + 8));
        atlas = m.x;
        tint = m.y;
        s.uv = lerp(rect.xy, rect.zw, s.uv);
    } else if (instance >= ranges.y && instance < ranges.z) {
        uint firstSkin = 16 + 24 * (ranges.y - ranges.x);
        uint bone = instance - ranges.y;
        skin = frameData.Load<Skin>(firstSkin + 8 * bone);
        tint = frameData.Load(firstSkin + 8 * (ranges.z - ranges.y) + 4 * bone);
        atlas = 3;
    }
    s.tint *= float3((tint >> 16) & 255, (tint >> 8) & 255, tint & 255) / 255.;
    alpha = float(tint >> 24) / 255.;
#else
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
#endif
#if HOST_ATLAS
    float4 color;
    if (atlas == 3) {
        uint2 size = uint2(skin.pixels[0], skin.pixels[1]);
        uint2 pixel = min(uint2(frac(s.uv) * float2(size)), size - 1);
        uint v = skin.pixels[2 + pixel.y * size.x + pixel.x];
        color = float4(v & 255, (v >> 8) & 255, (v >> 16) & 255, v >> 24) / 255.;
    } else if (atlas == 1)
        color = sampleAtlas(particleAtlas, s.uv);
    else if (atlas == 2)
        color = sampleAtlas(itemAtlas, s.uv);
    else
        color = sampleAtlas(blockAtlas, s.uv);
    color.a *= alpha;
    uint4 rgba = uint4(round(saturate(color) * 255.));
    s.texel = rgba.x | (rgba.y << 8) | (rgba.z << 16) | (rgba.w << 24);
#else
    s.texel = data.Load(data.Load(8) + 4 * (p.y * size.x + p.x));
#endif
    return s;
}

[shader("anyhit")] void any_hit_main(inout Hit hit, BuiltInTriangleIntersectionAttributes attr) {
#if HOST_ATLAS
    if ((geometries[InstanceID()].words[1 + (PrimitiveIndex() >> 1)] & 0x01000000) == 0)
        return;
#endif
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
#if HOST_ATLAS
        result = float4(rgb(s.texel) * s.tint, hit.t);
#else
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
#endif
    }
    film[pixel] = result;
}
