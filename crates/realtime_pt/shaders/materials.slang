module materials;
import camera;
import earth;
import contract_energy_lut;
import mers;
import surface;
#if OFFLINE_PHOTONS
import vcm;
#endif

public struct Params {
#if OFFLINE_PHOTONS
    public vcm::Iteration iteration;
    public float3 scene_center;
    public uint probe_count;
    public float3 scene_extent;
    public uint vcm_diagnostics;
#endif
    public Camera camera;
    public float3 sun;
    public uint frame;
    public uint *materials;
    public uint2 material_padding;
    public uint2 atlas_ticks;
    public uint has_materials;
    public uint roulette_start, seed, sample_group;
    public uint4 *history_read;
    public Camera previous_camera;
    public uint4 *history_write;
    public uint use_history, same_camera, history_frames, alias_offset;
    public uint view_fog_enabled, view_fog_padding;
    public Air air;
    public float2 rr_jitter;
    public uint4 *view_fog;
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

[[vk::binding(19, 0)]] Texture3D<float4> energy_table;
[[vk::binding(20, 0)]] SamplerState table_sampler;
public struct EnergyLut : openpbr::IEnergyLut {
    public func lookup(float3 uvw) -> float4 {
        return energy_table.SampleLevel(table_sampler, uvw, 0);
    }
};
