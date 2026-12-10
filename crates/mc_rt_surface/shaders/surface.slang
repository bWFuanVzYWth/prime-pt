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
[[vk::binding(6, 0)]] public Texture2D<float4> blockAtlas;
[[vk::binding(7, 0)]] Texture2D<float4> particleAtlas;
[[vk::binding(8, 0)]] Texture2D<float4> itemAtlas;
// 图集与 tint 均为 UNORM8；线性色彩表由会话在启动时上传。
[[vk::binding(18, 0)]] StructuredBuffer<float> srgb8;

// OMM 单面 BLAS 在实例上开启绕序剔除，其余实例显式禁用硬件裁背。
public extern static const bool USE_OMM = false;
public static const uint SURFACE_RAY_FLAGS =
    USE_OMM ? RAY_FLAG_CULL_BACK_FACING_TRIANGLES : RAY_FLAG_NONE;

public static const uint CUTOUT = 1u << 24;
public static const uint SINGLE_SIDED = 1u << 25;
static const uint TILED = 1u << 26;
static const uint OVERLAY = 1u << 27;
public static const uint TRANSLUCENT = 1u << 28;
// 动态网格用属性头的独立标记。面方向完整保留给地形。
static const uint FEATURE_HEADER = 1u << 30;
public static const uint FEATURE_NO_SHADOW = 8u;
public static const uint FEATURE_BEAM = 16u;
public static const float CUTOUT_ALPHA = 0.5;

// 普通面使用四对 UV，合并面在同一列存放矩形描述。规则表内的偏移相对于表首。
public struct Face {
    public uint *words;
    public uint quad;
    public uint flags;
    public bool fixedRect;
    public uint first_quad;
    public uint count;
    public uint alpha_bounds;
    public bool check_dielectric;
    public uint *rectangle() {
        return words + 1 + 6 * quad;
    }
};
public func world_feature(Face face) -> bool {
    return (face.words[0] & FEATURE_HEADER) != 0;
}
public func load_face(instance : uint, primitive : uint) -> Face {
    var words = geometries[instance].words;
    var quad = primitive >> 1;
    uint first = 0;
    if (words[0] == 0xffffffffu) {
        let map = words[1];
        let slot = map != 0 ? words[map + quad] : 0;
        let desc = words + 4 + 4 * slot;
        first = desc[1];
        quad -= first;
        words = words + desc[0];
    }
    let fixedRect = (words[0] >> 31) != 0;
    return {words,     quad,  fixedRect ? words[1 + 6 * quad] : words[1 + quad],
            fixedRect, first, words[0] & 0x3fffffffu,
            0,         true};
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
// 与 DecodeKey::constants 一致。无贴层使用独立哨兵，UV 能力掩码仅占低四位。
[[vk::constant_id(0)]] const uint TEXTURE_SOURCE = uint(TextureSource.Block);
[[vk::constant_id(1)]] const uint BASE_UV = 0;
[[vk::constant_id(2)]] const uint OVERLAY_UV = 0xffffffffu;
static const bool HAS_OVERLAY = OVERLAY_UV != 0xffffffffu;
static const bool FIXED_RECT =
    TEXTURE_SOURCE == uint(TextureSource.Tile) && !HAS_OVERLAY && BASE_UV == UV_RECTANGLE;

// 地形始终带段目录。普通动态模板以 quad 计数开头，使用同一入口解码。
func hit_face<let coverage_only : bool>(uint instance, uint primitive, bool static_geometry)
    -> Face {
    var words = geometries[instance].words;
    let quad = primitive >> 1;
    // 动态模板没有静态段描述，保守允许按实际纹素识别介质。
    uint first = 0, count, coverage = 1u << 23;
    bool uniform_flags = false;
    if (static_geometry || TEXTURE_SOURCE == uint(TextureSource.Tile) || words[0] == 0xffffffffu) {
        let desc = loadAligned<4>((uint4 *)(words + 4 + 4 * GeometryIndex()));
        words = words + desc.x;
        first = desc.y;
        count = desc.w;
        coverage = desc.z;
        if (coverage_only) {
            let mask = CUTOUT | TRANSLUCENT |
                       (HitKind() == HIT_KIND_TRIANGLE_FRONT_FACE ? 0 : SINGLE_SIDED);
            uniform_flags = ((coverage << 8) & mask) == 0;
        }
    } else {
        count = words[0] & 0x3fffffffu;
    }
    uint flags;
    [branch] if (uniform_flags) flags = coverage;
    else flags = FIXED_RECT ? words[1 + 6 * quad] : words[1 + quad];
    return {words,
            quad,
            flags,
            FIXED_RECT,
            first,
            count,
            coverage & 65535u,
            (coverage & (1u << 23)) != 0};
}

/// 用 GeometryIndex 定位命中属性，first_quad 用于恢复全局灯号。
public func load_hit_face(uint instance, uint primitive, bool static_geometry = false) -> Face {
    return hit_face<false>(instance, primitive, static_geometry);
}

/// 只提供 alpha 判定需要的标志。命中同一段的正面候选可忽略单面位的变化。
public func load_coverage_face(uint instance, uint primitive) -> Face {
    return hit_face<true>(instance, primitive, false);
}

func fixed_rect_pixel(Face face, uint primitive, float2 bary) -> int2 {
    let r = face.rectangle();
    let tile = tile_position(uint2(r[2], r[3]), primitive, bary);
    return rectangle_texel(r[1], r[4], r[5], tile.uv);
}

public struct SurfaceSample {
    public float4 texel;
    // 贴层 tint 高字节保存资源灯级加一，零表示沿用该面的强度。
    public uint overlay_level;
    public int2 pixel;
    public uint atlas;
    public bool on_overlay;
    // 非固定合并面复用规则表内的字偏移，在当前命中内计算法线 UV 导数。
    public uint uv_leaf;
};

struct DecodePolicy {
    TextureSource source;
    bool overlay;
    UvRules base_rules;
    UvRules overlay_rules;
};

// 提案和发光查询在同一重复单元内复用 Java 随机 UV 叶；跨单元的浮点舍入退回原选择。
public struct UvSelection {
    public uint2 cell;
    public uint leaf;
    public bool overlay, valid;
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
// 局部灯的提案坐标。合并面先选重复单元，再在该单元中映射纹素。
public struct LightUV {
    public float2 base, du, dv, warp;
    public uint source;
    public bool other_diagonal;
};
public func light_extent(Face face) -> uint2 {
    if ((face.flags & TILED) == 0 && !face.fixedRect)
        return 1;
    let r = face.fixedRect ? face.rectangle() : face.words + 1 + face.count + 8 * face.quad;
    return face.fixedRect ? uint2(r[2], r[3]) : uint2(r[1], r[2]);
}
public func bone_pixels(uint instance) -> uint * {
    let ranges = frameData.Load3(0);
    let skins = 16 + 24 * (ranges.y - ranges.x);
    return frameData.Load<Skin>(skins + 8 * (instance - ranges.y)).pixels;
}

public func light_uv<let attribute_words : uint, let hit_record : bool>(Face face, uint instance,
                                                                        uint2 cell) -> LightUV {
    UvSelection selected;
    return light_uv<attribute_words, hit_record>(face, instance, cell, selected);
}
public func light_uv<let attribute_words : uint, let hit_record : bool>(Face face, uint instance,
                                                                        uint2 cell,
                                                                        out UvSelection selected)
    -> LightUV {
    selected = {};
    let src = hit_record ? TextureSource(TEXTURE_SOURCE) : texture_source(face, instance);
    let record = face.words + 1 + face.count + 8 * face.quad;
    if (face.fixedRect || src == TextureSource.Tile) {
        uint mapping;
        uint *coords = face.words;
        if (face.fixedRect) {
            let r = face.rectangle();
            mapping = r[1];
            coords = r + 4;
        } else {
            let rules = face.words + 1 + (9 + attribute_words) * face.count;
            var root = record[0];
            let overlay = (face.flags & OVERLAY) != 0 && (rules[root + 1] >> 24) > 1;
            if ((face.flags & OVERLAY) != 0)
                root += overlay ? 2 : rules[root];
            let offset = select_uv(rules, root, record, cell, ALL_UV_RULES);
            selected = {cell, offset, overlay, true};
            let leaf = rules + offset;
            mapping = leaf[1];
            coords = leaf + 2;
        }
        if ((mapping & 2) != 0) {
            let a = float2(coords[0] & 65535, coords[0] >> 16);
            let span = float2(coords[1] & 65535, coords[1] >> 16) - a;
            let swap = (mapping & 4) != 0;
            return {a,
                    swap ? float2(0, span.y) : float2(span.x, 0),
                    swap ? float2(span.x, 0) : float2(0, span.y),
                    0.,
                    0,
                    false};
        }
        let a = asfloat(uint2(coords[4], coords[5]));
        let b = asfloat(uint2(coords[6], coords[7]));
        let d = asfloat(uint2(coords[10], coords[11]));
        let c = asfloat(uint2(coords[8], coords[9]));
        return {float2(coords[0], coords[1]) + a, b - a, d - a, (c - d) - (b - a), 0, mapping != 0};
    }
    var a = asfloat(uint2(record[0], record[1]));
    var du = asfloat(uint2(record[2], record[3])) - a;
    var dv = asfloat(uint2(record[6], record[7])) - a;
    var warp = (asfloat(uint2(record[4], record[5])) - asfloat(uint2(record[6], record[7]))) - du;
    uint source = src == TextureSource.Bone ? 3u : 0u;
    if (source == 3) {
        let skin = bone_pixels(instance);
        if (skin[0] == 0)
            source = skin[1];
    }
    if (src == TextureSource.Particle) {
        let offset = 16 + 24 * (instance - frameData.Load(0));
        let rect = asfloat(frameData.Load4(offset + 8));
        source = min(frameData.Load(offset), 2u);
        a = lerp(rect.xy, rect.zw, a);
        du *= rect.zw - rect.xy;
        dv *= rect.zw - rect.xy;
        warp *= rect.zw - rect.xy;
    }
    uint w, h;
    if (source == 3) {
        let data = bone_pixels(instance);
        w = data[0];
        h = data[1];
    } else if (source == 1)
        particleAtlas.GetDimensions(w, h);
    else if (source == 2)
        itemAtlas.GetDimensions(w, h);
    else
        blockAtlas.GetDimensions(w, h);
    let size = float2(w, h);
    return {a * size, du * size, dv * size, warp * size, source, false};
}

public struct Surface<let linear_rgb : bool, let attribute_words : uint> {
    static func decode_rgb(value : float3) -> float3 {
        if (!linear_rgb)
            return value;
        let p = uint3(round(saturate(value) * 255.));
        return float3(srgb8[p.x], srgb8[p.y], srgb8[p.z]);
    }
    static func decode_texel(value : float4) -> float4 {
        return float4(decode_rgb(value.rgb), value.a);
    }
    static func sample_atlas(atlas : Texture2D<float4>, uv : float2, tint : float4, source : uint)
        -> SurfaceSample {
        uint w, h;
        atlas.GetDimensions(w, h);
        let pixel = clamp(int2(uv * float2(w, h)), 0, int2(w, h) - 1);
        return {decode_texel(atlas.Load(int3(pixel, 0))) * tint, 0, pixel, source};
    }

    static func tint_rgb(packed : uint) -> float3 {
        let rgb = float3((packed >> 16) & 255, (packed >> 8) & 255, packed & 255) / 255.;
        return decode_rgb(rgb);
    }
    static func tint_argb(packed : uint) -> float4 {
        return float4(tint_rgb(packed), (packed >> 24) / 255.);
    }

    static func sample_fixed_rectangle(Face face, uint primitive, float2 bary) -> SurfaceSample {
        let pixel = fixed_rect_pixel(face, primitive, bary);
        let texel = decode_texel(blockAtlas.Load(int3(pixel, 0)));
        return {texel * float4(tint_rgb(face.flags), 1.), 0, pixel, 0};
    }

    static func sample_tile(face : Face, rect : uint *, rules : uint *, primitive : uint,
                            bary : float2, policy : DecodePolicy, selected : UvSelection)
        -> SurfaceSample {
        let tile = locate_tile(rect, primitive, bary);
        var root = rect[0];
        uint leaf;
        int2 pixel;
        float4 texel;
        uint tint = face.flags;
        bool on_overlay = false;
        let reuse = selected.valid && all(selected.cell == tile.cell);
        if (policy.overlay) {
            leaf = reuse && selected.overlay
                       ? selected.leaf
                       : select_uv(rules, root + 2, rect, tile.cell, policy.overlay_rules);
            pixel = leaf_texel(rules + leaf, tile, policy.overlay_rules);
            texel = blockAtlas.Load(int3(pixel, 0));
            on_overlay = texel.a >= CUTOUT_ALPHA;
            if (on_overlay)
                tint = rules[root + 1];
            else
                root += rules[root];
        }
        if (!on_overlay) {
            leaf = reuse && !selected.overlay
                       ? selected.leaf
                       : select_uv(rules, root, rect, tile.cell, policy.base_rules);
            pixel = leaf_texel(rules + leaf, tile, policy.base_rules);
            texel = blockAtlas.Load(int3(pixel, 0));
        }
        return {decode_texel(texel) * float4(tint_rgb(tint), 1),
                on_overlay ? tint >> 24 : 0,
                pixel,
                0,
                on_overlay,
                leaf};
    }

    static func quad_uv(uv : uint *, primitive : uint, bary : float2) -> float2 {
        let middle = 2 + 2 * (primitive & 1);
        let a = asfloat(uint2(uv[0], uv[1]));
        let b = asfloat(uint2(uv[middle], uv[middle + 1]));
        let c = asfloat(uint2(uv[middle + 2], uv[middle + 3]));
        return (1 - bary.x - bary.y) * a + bary.x * b + bary.y * c;
    }

    static func particle_texel(index : uint, uv : float2, face_tint : float4) -> SurfaceSample {
        let base = 16 + 24 * index;
        let material = frameData.Load2(base);
        let rect = asfloat(frameData.Load4(base + 8));
        let coord = lerp(rect.xy, rect.zw, uv);
        let tint = face_tint * tint_argb(material.y);
        switch (material.x) {
        case 1:
            return sample_atlas(particleAtlas, coord, tint, 1);
        case 2:
            return sample_atlas(itemAtlas, coord, tint, 2);
        default:
            return sample_atlas(blockAtlas, coord, tint, 0);
        }
    }

    static func bone_texel(index : uint, ranges : uint3, coord : float2, tint : float4)
        -> SurfaceSample {
        let skins = 16 + 24 * (ranges.y - ranges.x);
        let colors = skins + 8 * (ranges.z - ranges.y);
        let skin = frameData.Load<Skin>(skins + 8 * index);
        let combined = tint_argb(frameData.Load(colors + 4 * index)) * tint;
        if (skin.pixels[0] == 0) {
            return skin.pixels[1] == 2 ? sample_atlas(itemAtlas, coord, combined, 2)
                                       : sample_atlas(blockAtlas, coord, combined, 0);
        }
        let size = uint2(skin.pixels[0], skin.pixels[1]);
        let pixel = min(uint2(frac(coord) * float2(size)), size - 1);
        let rgba = skin.pixels[2 + pixel.y * size.x + pixel.x];
        let texel = float4(rgba & 255, (rgba >> 8) & 255, (rgba >> 16) & 255, rgba >> 24) / 255.;
        return {decode_texel(texel) * combined, 0, int2(0), 3};
    }

    static func sample(face : Face, instance : uint, primitive : uint, bary : float2,
                       policy : DecodePolicy, selected : UvSelection) -> SurfaceSample {
        let count = face.count;
        let records = face.words + 1 + count;
        let uv = records + 8 * face.quad;
        if (policy.source == TextureSource.Tile)
            return sample_tile(face, uv, records + (8 + attribute_words) * count, primitive, bary,
                               policy, selected);

        let coord = quad_uv(uv, primitive, bary);
        if (world_feature(face)) {
            let data = records + (8 + attribute_words) * count + 5 * face.quad;
            let middle = 2 + (primitive & 1);
            let tint = (1. - bary.x - bary.y) * tint_argb(data[1]) +
                       bary.x * tint_argb(data[middle]) + bary.y * tint_argb(data[middle + 1]);
            let source = data[0];
            if (source == 0xfffffffeu)
                return sample_atlas(blockAtlas, coord, tint, 0);
            if (source == 0xfffffffdu)
                return sample_atlas(itemAtlas, coord, tint, 2);
            if (source == 0xffffffffu)
                return {tint, 0, int2(0), 3};
            let image = face.words + source;
            let size = uint2(image[0], image[1]);
            let wrapped = (face.flags & FEATURE_BEAM) != 0 ? frac(coord) : saturate(coord);
            let at = min(uint2(wrapped * float2(size)), size - 1);
            let rgba = image[2 + at.y * size.x + at.x];
            let texel =
                float4(rgba & 255, (rgba >> 8) & 255, (rgba >> 16) & 255, rgba >> 24) / 255.;
            return {decode_texel(texel) * tint, 0, int2(at), 3};
        }
        let tint = float4(tint_rgb(face.flags), 1);
        // 动态帧头按粒子起点、骨骼起点、骨骼终点排列。其余实例采样方块图集。
        if (policy.source == TextureSource.Particle)
            return particle_texel(instance - frameData.Load(0), coord, tint);
        if (policy.source == TextureSource.Bone) {
            let ranges = frameData.Load3(0);
            return bone_texel(instance - ranges.y, ranges, coord, tint);
        }
        return sample_atlas(blockAtlas, coord, tint, 0);
    }

    // 仅在命中带法线图的原版纹素时查询。返回当前三角形两条边对应的 UV 差。
    public static func normal_uv_edges(Face face, uint primitive, float2 bary, SurfaceSample hit,
                                       out float2 ab, out float2 ac) {
        if (TEXTURE_SOURCE != uint(TextureSource.Tile)) {
            let uv = face.words + 1 + face.count + 8 * face.quad;
            let middle = 2 + 2 * (primitive & 1);
            let a = asfloat(loadAligned<4>((uint2 *)uv));
            ab = asfloat(loadAligned<4>((uint2 *)(uv + middle))) - a;
            ac = asfloat(loadAligned<4>((uint2 *)(uv + middle + 2))) - a;
            return;
        }
        float2 du, dv;
        uint2 extent;
        if (face.fixedRect) {
            let r = face.rectangle();
            extent = uint2(r[2], r[3]);
            mapping_axes(r[1], r + 4, tile_position(extent, primitive, bary), du, dv,
                         UvRules(false, false, true, false));
        } else {
            let rect = face.words + 1 + face.count + 8 * face.quad;
            let tile = locate_tile(rect, primitive, bary);
            extent = uint2(rect[1], rect[2]);
            let shape = UvRules.from_mask(HAS_OVERLAY && hit.on_overlay ? OVERLAY_UV : BASE_UV);
            let leaf = face.words + 1 + (9 + attribute_words) * face.count + hit.uv_leaf;
            mapping_axes(leaf[1], leaf + 2, tile, du, dv, shape);
        }
        du *= extent.x;
        dv *= extent.y;
        ab = (primitive & 1) == 0 ? du : du + dv;
        ac = (primitive & 1) == 0 ? du + dv : dv;
    }
    /// 按当前 hit group 的特化常量解码纹理和乘色。
    public static func decode(face : Face, instance : uint, primitive : uint, bary : float2)
        -> SurfaceSample {
        if (FIXED_RECT)
            return sample_fixed_rectangle(face, primitive, bary);
        let base = UvRules.from_mask(BASE_UV);
        let top = UvRules.from_mask(OVERLAY_UV);
        return sample(face, instance, primitive, bary,
                      DecodePolicy(TextureSource(TEXTURE_SOURCE), HAS_OVERLAY, base, top), {});
    }

    public static func sample_dynamic(face : Face, instance : uint, primitive : uint, bary : float2)
        -> SurfaceSample {
        return sample_dynamic(face, instance, primitive, bary, {});
    }
    public static func sample_dynamic(face : Face, instance : uint, primitive : uint, bary : float2,
                                      selected : UvSelection) -> SurfaceSample {
        if (face.fixedRect)
            return sample_fixed_rectangle(face, primitive, bary);
        let policy = DecodePolicy(texture_source(face, instance), (face.flags & OVERLAY) != 0,
                                  ALL_UV_RULES, ALL_UV_RULES);
        return sample(face, instance, primitive, bary, policy, selected);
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

// 两侧各留一个量化单位以覆盖 UNORM 舍入。
public func cutout_covered<let attribute_words : uint>(Face face, uint instance, uint primitive,
                                                       float2 bary) -> bool {
    if (face.fixedRect) {
        if ((face.alpha_bounds & 255u) > 128u)
            return true;
        if ((face.alpha_bounds >> 8) > 128u)
            return false;
    }
    return Surface<false, attribute_words>.decode(face, instance, primitive, bary).texel.a >=
           CUTOUT_ALPHA;
}

public func covered<let attribute_words : uint>(attr : BuiltInTriangleIntersectionAttributes,
                                                alpha_layers : uint) -> bool {
    let instance = InstanceID();
    let primitive = PrimitiveIndex();
    let face = load_coverage_face(instance, primitive);
    let candidate = classify_candidate(face.flags, alpha_layers);
    if (candidate != Candidate.SampleAlpha)
        return candidate == Candidate.Accept;
    if ((face.flags & CUTOUT) != 0)
        return cutout_covered<attribute_words>(face, instance, primitive, attr.barycentrics);
    return Surface<false, attribute_words>.decode(face, instance, primitive, attr.barycentrics)
               .texel.a > 0.;
}
