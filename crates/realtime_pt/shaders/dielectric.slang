module dielectric;
import color;
import materials;
import surface;
import math_frame;
import math_delta;
import closure_reflection;
import contract_flags;

namespace dielectric {
[[vk::constant_id(2)]] const uint FRESNEL_LINEAR = 0;
// xyz 为工作色域内的消光系数，w 为绝对折射率。长度单位为方块。
public static const float4 AIR = float4(0., 0., 0., 1.);
public func medium(float3 unit_transmission, float ior) -> float4 {
    let t = color::LinearBt709(unit_transmission).to_linear_bt2020().value();
    return float4(-log(clamp(t, 1e-6, 1.)), ior);
}
public func water() -> float4 {
    return medium(exp(-float3(0.2916, 0.04444, 0.010182)), 1.333);
}
public func entry_at(SurfaceSample hit) -> uint {
    uint entry = 0;
    if (params.has_materials != 0 && hit.atlas == 0) {
        let data = params.materials;
        let grid = data[7];
        if (grid != 0) {
            let cell = uint2(hit.pixel) >> data[3];
            entry = data[grid + cell.y * data[2] + cell.x];
        }
    }
    return entry;
}
public func interior(SurfaceSample hit, uint entry) -> float4 {
    if ((entry >> 31) != 0)
        return water();
    // 同一染色玻璃使用 sprite 中点定义一格的透过率。透明中点表示无色玻璃。
    let pixel = entry != 0 ? int2(entry & 0x3fff, (entry >> 16) & 0x3fff) : hit.pixel;
    let reference = hit.atlas == 0
                        ? blockAtlas.Load(int3(pixel, 0))
                        : float4(color::LinearBt709(hit.texel.rgb).to_bt709().value(), hit.texel.a);
    let t = reference.a == 0. ? float3(1.)
                              : color::Bt709(0.6 + 0.4 * reference.rgb).to_linear_bt709().value();
    return medium(t, 1.5);
}
public func scatter(float3 direction, float3 normal, float eta, float u, out float3 outgoing,
                    out float3 weight) -> bool {
    let basis = openpbr::kernel::frame_from_normal(normal);
    let wi = openpbr::kernel::to_local(basis, -direction);
    let sample =
        openpbr::kernel::refractive_delta_sample(wi, u, openpbr::closure::dielectric_fresnel(eta),
                                                 openpbr::kernel::LOBE_ALL, FRESNEL_LINEAR == 0);
    weight = sample.pdf > 0. ? sample.response.value / sample.pdf : float3(0.);
    outgoing = normalize(openpbr::kernel::to_world(basis, sample.wo));
    return sample.wo.z < 0.;
}
} // namespace dielectric
