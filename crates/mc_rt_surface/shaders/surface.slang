module surface;
import color;
import terrain_uv;

// 每条管线自行定义绑定 1 的输出图像、绑定 5 的参数。
struct InstanceGeometry {
    uint *words;
};
struct Skin {
    uint *pixels;
};
[[vk::binding(0, 0)]] public RaytracingAccelerationStructure scene;
// 2 供可选的显示转换阶段使用。
[[vk::binding(3, 0)]] ByteAddressBuffer frameData;
[[vk::binding(4, 0)]] StructuredBuffer<InstanceGeometry> geometries;
[[vk::binding(6, 0)]] Texture2D<float4> blockAtlas;
[[vk::binding(7, 0)]] Texture2D<float4> particleAtlas;
[[vk::binding(8, 0)]] Texture2D<float4> itemAtlas;

// OMM 单面 BLAS 在实例上开启绕序剔除，其余实例显式禁用硬件裁背。
public extern static const bool USE_OMM = false;
public static const uint SURFACE_RAY_FLAGS =
    USE_OMM ? RAY_FLAG_CULL_BACK_FACING_TRIANGLES : RAY_FLAG_NONE;

public static const uint CUTOUT = 1u << 24;
public static const uint SINGLE_SIDED = 1u << 25;
static const uint TILED = 1u << 26;
static const uint OVERLAY = 1u << 27;
public static const uint TRANSLUCENT = 1u << 28;
public static const float CUTOUT_ALPHA = 0.5;

// 普通面使用四对 UV，合并面在同一列存放矩形描述。规则表内的偏移相对于表首。
public struct Face {
    public uint *words;
    public uint quad;
    public uint flags;
    public bool fixedRect;
    public uint *rectangle() {
        return words + 1 + 6 * quad;
    }
};
public func load_face(instance : uint, primitive : uint) -> Face {
    let words = geometries[instance].words;
    let quad = primitive >> 1;
    let fixedRect = (words[0] >> 31) != 0;
    return {words, quad, fixedRect ? words[1 + 6 * quad] : words[1 + quad], fixedRect};
}

// 固定帧头含粒子、骨骼、末尾、动态实例起点。静态面只需读帧头。
public func instance_emission_gain(instance : uint) -> float {
    let ranges = frameData.Load4(0);
    if (instance < ranges.w || instance >= ranges.z)
        return 0.;
    let table = 16 + 24 * (ranges.y - ranges.x) + 12 * (ranges.z - ranges.y);
    return asfloat(frameData.Load(table + 4 * (instance - ranges.w)));
}

enum TextureSource : uint {
    Block,
    Tile,
    Particle,
    Bone
};
// CPU 按当前 hit group 的解码方式填充这十个 Vulkan 特化常量。
[[vk::constant_id(0)]] const uint TEXTURE_SOURCE = uint(TextureSource.Block);
[[vk::constant_id(1)]] const bool HAS_OVERLAY = false;
[[vk::constant_id(2)]] const bool BASE_WEIGHTED = false;
[[vk::constant_id(3)]] const bool BASE_MULTIPART = false;
[[vk::constant_id(4)]] const bool BASE_RECTANGLE = false;
[[vk::constant_id(5)]] const bool BASE_QUAD = false;
[[vk::constant_id(6)]] const bool OVERLAY_WEIGHTED = false;
[[vk::constant_id(7)]] const bool OVERLAY_MULTIPART = false;
[[vk::constant_id(8)]] const bool OVERLAY_RECTANGLE = false;
[[vk::constant_id(9)]] const bool OVERLAY_QUAD = false;

static const bool FIXED_RECT = TEXTURE_SOURCE == uint(TextureSource.Tile) && !HAS_OVERLAY &&
                               !BASE_WEIGHTED && !BASE_MULTIPART && BASE_RECTANGLE && !BASE_QUAD;

// 当前 SBT 记录已经确定布局，无需先读几何头。load_face 用于按灯号查询其他几何。
public func load_hit_face(uint instance, uint primitive) -> Face {
    let words = geometries[instance].words;
    let quad = primitive >> 1;
    return {words, quad, FIXED_RECT ? words[1 + 6 * quad] : words[1 + quad], FIXED_RECT};
}

func fixed_rect_texel(Face face, uint primitive, float2 bary) -> float4 {
    let r = face.rectangle();
    let tile = tile_position(uint2(r[2], r[3]), primitive, bary);
    return blockAtlas.Load(int3(rectangle_texel(r[1], r[4], r[5], tile.uv), 0));
}

// 只在原版跨帧 alpha 界可决定本条射线时提前结束。留一格余量覆盖 UNORM 舍入。
public func stochastic_alpha(Face face, uint primitive, float2 bary, float u) -> bool {
    let bounds = face.rectangle()[1];
    let lo = (bounds >> 8) & 255;
    let hi = 255 - ((bounds >> 16) & 255);
    if (u < (float(lo) - 1.) / 255.)
        return true;
    if (u >= (float(hi) + 1.) / 255.)
        return false;
    return u < fixed_rect_texel(face, primitive, bary).a;
}

public struct SurfaceSample {
    public float4 texel;
    // 贴层 tint 高字节保存资源灯级加一，零表示沿用该面的强度。
    public uint overlay_level;
};

struct DecodePolicy {
    TextureSource source;
    bool overlay;
    UvRules base_rules;
    UvRules overlay_rules;
};

// 按灯号采样其他实例时，从面和动态帧表恢复纹理来源。
func texture_source(face : Face, instance : uint) -> TextureSource {
    if ((face.flags & TILED) != 0)
        return TextureSource.Tile;
    let ranges = frameData.Load3(0);
    if (instance >= ranges.x && instance < ranges.y)
        return TextureSource.Particle;
    if (instance >= ranges.y && instance < ranges.z)
        return TextureSource.Bone;
    return TextureSource.Block;
}

// CPU 的属性布局在整条管线中固定。线性材质分别解码纹理和乘色后再相乘。
public struct Surface<let linear_rgb : bool, let attribute_words : uint> {
    static func decode_rgb(value : float3) -> float3 {
        return linear_rgb ? color::Bt709(value).to_linear_bt709().value() : value;
    }
    static func decode_texel(value : float4) -> float4 {
        return float4(decode_rgb(value.rgb), value.a);
    }
    static func sample_atlas(atlas : Texture2D<float4>, uv : float2) -> float4 {
        uint w, h;
        atlas.GetDimensions(w, h);
        let pixel = clamp(int2(uv * float2(w, h)), 0, int2(w, h) - 1);
        return decode_texel(atlas.Load(int3(pixel, 0)));
    }

    static func tint_rgb(packed : uint) -> float3 {
        let rgb = float3((packed >> 16) & 255, (packed >> 8) & 255, packed & 255) / 255.;
        return decode_rgb(rgb);
    }
    static func tint_argb(packed : uint) -> float4 {
        return float4(tint_rgb(packed), (packed >> 24) / 255.);
    }

    static func sample_tile(face : Face, rect : uint *, rules : uint *, primitive : uint,
                            bary : float2, policy : DecodePolicy) -> SurfaceSample {
        let tile = locate_tile(rect, primitive, bary);
        var rule = rules + rect[0];
        if (policy.overlay) {
            let pixel = tile_texel(rule + 2, rect, tile, policy.overlay_rules);
            let top = blockAtlas.Load(int3(pixel, 0));
            if (top.a >= CUTOUT_ALPHA)
                return {decode_texel(top) * float4(tint_rgb(rule[1]), 1), rule[1] >> 24};
            rule = rule + rule[0];
        }
        let pixel = tile_texel(rule, rect, tile, policy.base_rules);
        return {decode_texel(blockAtlas.Load(int3(pixel, 0))) * float4(tint_rgb(face.flags), 1), 0};
    }

    static func quad_uv(uv : uint *, primitive : uint, bary : float2) -> float2 {
        let middle = 2 + 2 * (primitive & 1);
        let a = asfloat(uint2(uv[0], uv[1]));
        let b = asfloat(uint2(uv[middle], uv[middle + 1]));
        let c = asfloat(uint2(uv[middle + 2], uv[middle + 3]));
        return (1 - bary.x - bary.y) * a + bary.x * b + bary.y * c;
    }

    static func particle_texel(index : uint, uv : float2, face_tint : float4) -> float4 {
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

    static func bone_texel(index : uint, ranges : uint3, coord : float2, tint : float4) -> float4 {
        let skins = 16 + 24 * (ranges.y - ranges.x);
        let colors = skins + 8 * (ranges.z - ranges.y);
        let skin = frameData.Load<Skin>(skins + 8 * index);
        let size = uint2(skin.pixels[0], skin.pixels[1]);
        let pixel = min(uint2(frac(coord) * float2(size)), size - 1);
        let rgba = skin.pixels[2 + pixel.y * size.x + pixel.x];
        let texel = float4(rgba & 255, (rgba >> 8) & 255, (rgba >> 16) & 255, rgba >> 24) / 255.;
        return decode_texel(texel) * tint_argb(frameData.Load(colors + 4 * index)) * tint;
    }

    static func sample(face : Face, instance : uint, primitive : uint, bary : float2,
                       policy : DecodePolicy) -> SurfaceSample {
        let count = face.words[0];
        let records = face.words + 1 + count;
        let uv = records + 8 * face.quad;
        if (policy.source == TextureSource.Tile)
            return sample_tile(face, uv, records + (8 + attribute_words) * count, primitive, bary,
                               policy);

        let coord = quad_uv(uv, primitive, bary);
        let tint = float4(tint_rgb(face.flags), 1);
        // 动态帧头按粒子起点、骨骼起点、骨骼终点排列。其余实例采样方块图集。
        if (policy.source == TextureSource.Particle)
            return {particle_texel(instance - frameData.Load(0), coord, tint), 0};
        if (policy.source == TextureSource.Bone) {
            let ranges = frameData.Load3(0);
            return {bone_texel(instance - ranges.y, ranges, coord, tint), 0};
        }
        return {sample_atlas(blockAtlas, coord) * tint, 0};
    }

    /// 按当前 hit group 的特化常量解码纹理和乘色。
    public static func decode(face : Face, instance : uint, primitive : uint, bary : float2)
        -> SurfaceSample {
        if (FIXED_RECT)
            return {decode_texel(fixed_rect_texel(face, primitive, bary)) *
                        float4(tint_rgb(face.flags), 1.),
                    0};
        let base = UvRules(BASE_WEIGHTED, BASE_MULTIPART, BASE_RECTANGLE, BASE_QUAD);
        let top = UvRules(OVERLAY_WEIGHTED, OVERLAY_MULTIPART, OVERLAY_RECTANGLE, OVERLAY_QUAD);
        return sample(face, instance, primitive, bary,
                      DecodePolicy(TextureSource(TEXTURE_SOURCE), HAS_OVERLAY, base, top));
    }

    public static func sample_dynamic(face : Face, instance : uint, primitive : uint, bary : float2)
        -> SurfaceSample {
        if (face.fixedRect)
            return {decode_texel(fixed_rect_texel(face, primitive, bary)) *
                        float4(tint_rgb(face.flags), 1.),
                    0};
        let policy = DecodePolicy(texture_source(face, instance), (face.flags & OVERLAY) != 0,
                                  ALL_UV_RULES, ALL_UV_RULES);
        return sample(face, instance, primitive, bary, policy);
    }
};

// 已证明覆盖率的面在上传时清除 CUTOUT。单面模型仍需按绕序裁背。
public enum Candidate {
    Reject,
    Accept,
    SampleAlpha
};
public func classify_candidate(flags : uint, alpha_layers : uint) -> Candidate {
    let back = (flags & SINGLE_SIDED) != 0 && HitKind() != HIT_KIND_TRIANGLE_FRONT_FACE;
    if (USE_OMM) {
        // 已知微三角由硬件接收或剔除。仅需裁背的候选可直接结束。
        [branch] if ((flags & alpha_layers) == 0) return back ? Candidate.Reject : Candidate.Accept;
        return back ? Candidate.Reject : Candidate.SampleAlpha;
    }
    if (back)
        return Candidate.Reject;
    return (flags & alpha_layers) == 0 ? Candidate.Accept : Candidate.SampleAlpha;
}

public func covered<let attribute_words : uint>(attr : BuiltInTriangleIntersectionAttributes,
                                                alpha_layers : uint) -> bool {
    let instance = InstanceID();
    let primitive = PrimitiveIndex();
    let face = load_hit_face(instance, primitive);
    let candidate = classify_candidate(face.flags, alpha_layers);
    if (candidate != Candidate.SampleAlpha)
        return candidate == Candidate.Accept;
    let alpha =
        Surface<false, attribute_words>.decode(face, instance, primitive, attr.barycentrics).texel.a;
    return (face.flags & CUTOUT) != 0 ? alpha >= CUTOUT_ALPHA : alpha > 0;
}
