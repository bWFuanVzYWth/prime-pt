module materials;
import camera;
import earth;
import contract_energy_lut;
import mers;
import surface;

public struct Params {
    public Camera camera;
    public float3 sun;
    public uint frame;
    public uint *materials;
    public uint *energy_lut;
    public uint2 atlas_ticks;
    public uint has_materials;
    public uint roulette_start, seed, sample_group;
    public uint4 *history_read;
    public Camera previous_camera;
    public uint4 *history_write;
    public uint use_history, same_camera, history_frames, padding;
    public Air air;
    public uint *rr_planes;
    public uint rr_enabled, rr_pad;
    public float2 rr_jitter;
};
[[vk::binding(5, 0)]] public ConstantBuffer<Params> params;

public func material_texel<let emission_only : bool = false>(SurfaceSample hit, uint flags,
                                                             uint features = mers::ALL)
    -> mers::Sample {
    // 纯预设记录只在同代图集上传成功后才绑定到几何。动态和未命中目录的记录保留检查。
    if ((features & mers::PRESET) == 0 ||
        ((features & mers::FALLBACK) != 0 && params.has_materials == 0)) {
        mers::Sample empty = {};
        return empty;
    }
    let coverage = (flags & CUTOUT) != 0 ? 1u : (flags & TRANSLUCENT) != 0 ? 2u : 0u;
    return mers::lookup<emission_only>(params.materials, uint2(hit.pixel), hit.atlas,
                                       params.atlas_ticks, coverage, features);
}

public struct EnergyLut : openpbr::IEnergyLut {
    public uint *words;
    func fetch(uint3 p) -> float4 {
        let addr = words + 2 * ((p.z * 32 + p.y) * 44 + p.x);
        let pair = loadAligned<4>((uint2 *)addr);
        return float4(unpackHalf2x16ToFloat(pair.x), unpackHalf2x16ToFloat(pair.y));
    }
    public func lookup(float3 uvw) -> float4 {
        let size = uint3(44, 32, 159);
        let p = clamp(uvw * float3(size) - 0.5, 0., float3(size - 1));
        let lo = uint3(p);
        let hi = min(lo + 1, size - 1);
        let f = frac(p);
        let a = lerp(fetch(lo), fetch(uint3(hi.x, lo.yz)), f.x);
        let b = lerp(fetch(uint3(lo.x, hi.y, lo.z)), fetch(uint3(hi.xy, lo.z)), f.x);
        let c = lerp(fetch(uint3(lo.xy, hi.z)), fetch(uint3(hi.x, lo.y, hi.z)), f.x);
        let d = lerp(fetch(uint3(lo.x, hi.yz)), fetch(hi), f.x);
        return lerp(lerp(a, b, f.y), lerp(c, d, f.y), f.z);
    }
};
