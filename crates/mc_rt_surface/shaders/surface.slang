#include "terrain_uv.slang"

// 包含此文件的渲染入口提供 Params 类型和 FILM_FORMAT。
struct InstanceGeometry {
    uint *words;
};
struct Skin {
    uint *pixels;
};
[[vk::binding(0, 0)]] RaytracingAccelerationStructure scene;
[[vk::binding(1, 0)]] [[vk::image_format(FILM_FORMAT)]] RWTexture2D<float4> film;
// 2 供可选的显示转换阶段使用。
[[vk::binding(3, 0)]] ByteAddressBuffer frameData;
[[vk::binding(4, 0)]] StructuredBuffer<InstanceGeometry> geometries;
[[vk::binding(5, 0)]] ConstantBuffer<Params> params;
[[vk::binding(6, 0)]] Texture2D<float4> blockAtlas;
[[vk::binding(7, 0)]] Texture2D<float4> particleAtlas;
[[vk::binding(8, 0)]] Texture2D<float4> itemAtlas;

// OMM 单面 BLAS 在实例上开启绕序剔除，其余实例显式禁用硬件裁背。
#ifdef OPACITY_MICROMAP
static const uint SURFACE_RAY_FLAGS = RAY_FLAG_CULL_BACK_FACING_TRIANGLES;
#else
static const uint SURFACE_RAY_FLAGS = RAY_FLAG_NONE;
#endif

static const uint CUTOUT = 1u << 24;
static const uint SINGLE_SIDED = 1u << 25;
static const uint TILED = 1u << 26;
static const uint OVERLAY = 1u << 27;
static const uint TRANSLUCENT = 1u << 28;
static const float CUTOUT_ALPHA = 0.5;

// UV 与规则表之间可附加每个 quad 的顶点属性列。
#ifndef POSITION_WORDS_PER_QUAD
#define POSITION_WORDS_PER_QUAD 0
#endif

// 默认保留图集编码值；需要线性材质的渲染器提供 RGB 解码函数。
#ifndef DECODE_RGB
#define DECODE_RGB(value) (value)
#endif
func decode_texel(value : float4) -> float4 {
    return float4(DECODE_RGB(value.rgb), value.a);
}
func sample_atlas(atlas : Texture2D<float4>, uv : float2) -> float4 {
    uint w, h;
    atlas.GetDimensions(w, h);
    let pixel = clamp(int2(uv * float2(w, h)), 0, int2(w, h) - 1);
    return decode_texel(atlas.Load(int3(pixel, 0)));
}

func tint_rgb(packed : uint) -> float3 {
    let rgb = float3((packed >> 16) & 255, (packed >> 8) & 255, packed & 255) / 255.;
    return DECODE_RGB(rgb);
}
func tint_argb(packed : uint) -> float4 {
    return float4(tint_rgb(packed), (packed >> 24) / 255.);
}

// 普通面使用四对 UV，合并面在同一列存放矩形描述。规则表内的偏移相对于表首。
struct Face {
    uint *words;
    uint quad;
    uint flags;
};
func load_face(instance : uint, primitive : uint) -> Face {
    let words = geometries[instance].words;
    let quad = primitive >> 1;
    return {words, quad, words[1 + quad]};
}

func sample_tile(face : Face, rect : uint *, rules : uint *, primitive : uint, bary : float2)
    -> float4 {
    let tile = locate_tile(rect, primitive, bary);
    var rule = rules + rect[0];
    if ((face.flags & OVERLAY) != 0) {
        let pixel = tile_texel(rule + 2, rect, tile);
        let top = blockAtlas.Load(int3(pixel, 0));
        if (top.a >= CUTOUT_ALPHA)
            return decode_texel(top) * float4(tint_rgb(rule[1]), 1);
        rule = rule + rule[0];
    }
    let pixel = tile_texel(rule, rect, tile);
    return decode_texel(blockAtlas.Load(int3(pixel, 0))) * float4(tint_rgb(face.flags), 1);
}

func quad_uv(uv : uint *, primitive : uint, bary : float2) -> float2 {
    let middle = 2 + 2 * (primitive & 1);
    let a = asfloat(uint2(uv[0], uv[1]));
    let b = asfloat(uint2(uv[middle], uv[middle + 1]));
    let c = asfloat(uint2(uv[middle + 2], uv[middle + 3]));
    return (1 - bary.x - bary.y) * a + bary.x * b + bary.y * c;
}

func particle_texel(index : uint, uv : float2, face_tint : float4) -> float4 {
    let base = 16 + 24 * index;
    let material = frameData.Load2(base);
    let rect = asfloat(frameData.Load4(base + 8));
    let coord = lerp(rect.xy, rect.zw, uv);
    let tint = face_tint * tint_argb(material.y);
    switch (material.x) {
    case 1:
        return sample_atlas(particleAtlas, coord) * tint;
    case 2:
        return sample_atlas(itemAtlas, coord) * tint;
    default:
        return sample_atlas(blockAtlas, coord) * tint;
    }
}

func bone_texel(index : uint, ranges : uint3, coord : float2, tint : float4) -> float4 {
    let skins = 16 + 24 * (ranges.y - ranges.x);
    let colors = skins + 8 * (ranges.z - ranges.y);
    let skin = frameData.Load<Skin>(skins + 8 * index);
    let size = uint2(skin.pixels[0], skin.pixels[1]);
    let pixel = min(uint2(frac(coord) * float2(size)), size - 1);
    let rgba = skin.pixels[2 + pixel.y * size.x + pixel.x];
    let texel = float4(rgba & 255, (rgba >> 8) & 255, (rgba >> 16) & 255, rgba >> 24) / 255.;
    return decode_texel(texel) * tint_argb(frameData.Load(colors + 4 * index)) * tint;
}

func surface(face : Face, instance : uint, primitive : uint, bary : float2) -> float4 {
    let count = face.words[0];
    let records = face.words + 1 + count;
    let uv = records + 8 * face.quad;
    if ((face.flags & TILED) != 0)
        return sample_tile(face, uv, records + (8 + POSITION_WORDS_PER_QUAD) * count, primitive,
                           bary);

    let coord = quad_uv(uv, primitive, bary);
    let tint = float4(tint_rgb(face.flags), 1);
    // 动态帧头按粒子起点、骨骼起点、骨骼终点排列。其余实例采样方块图集。
    let ranges = frameData.Load3(0);
    if (instance >= ranges.x && instance < ranges.y)
        return particle_texel(instance - ranges.x, coord, tint);
    if (instance >= ranges.y && instance < ranges.z)
        return bone_texel(instance - ranges.y, ranges, coord, tint);
    return sample_atlas(blockAtlas, coord) * tint;
}

// 已证明覆盖率的面在上传时清除 CUTOUT。单面模型仍需按绕序裁背。
enum Candidate {
    Reject,
    Accept,
    SampleAlpha
};
func classify_candidate(flags : uint, alpha_layers : uint) -> Candidate {
    let back = (flags & SINGLE_SIDED) != 0 && HitKind() != HIT_KIND_TRIANGLE_FRONT_FACE;
#ifdef OPACITY_MICROMAP
    // 已知微三角由硬件接收或剔除。仅需裁背的候选可直接结束。
    [branch] if ((flags & alpha_layers) == 0) return back ? Candidate.Reject : Candidate.Accept;
    return back ? Candidate.Reject : Candidate.SampleAlpha;
#else
    if (back)
        return Candidate.Reject;
    return (flags & alpha_layers) == 0 ? Candidate.Accept : Candidate.SampleAlpha;
#endif
}

func covered(attr : BuiltInTriangleIntersectionAttributes, alpha_layers : uint) -> bool {
    let instance = InstanceID();
    let primitive = PrimitiveIndex();
    let face = load_face(instance, primitive);
    let candidate = classify_candidate(face.flags, alpha_layers);
    if (candidate != Candidate.SampleAlpha)
        return candidate == Candidate.Accept;
    let alpha = surface(face, instance, primitive, attr.barycentrics).a;
    return (face.flags & CUTOUT) != 0 ? alpha >= CUTOUT_ALPHA : alpha > 0;
}
