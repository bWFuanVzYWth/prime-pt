import labpbr_surface;
import api;
import math;

// 匹配 IOR 的漫射对照不读取能量表。
public struct MatchedIor : openpbr::IEnergyLut {
    public func lookup(uvw : float3) -> float4 {
        return 0;
    }
};

[DllExport] public int main() {
    let dark = float3(0.5, 0.25, 0.125);
    let mixed = labpbr::opaque_material(dark, 0.4, 1.5, 0.25, 0.5, true);
    if (any(mixed.base_roughness != float4(dark, 0.4)) ||
        any(mixed.surface != float4(1.5, 0.25, 0.5, 0)) ||
        any(mixed.subsurface_albedo() != float3(0.75, 0.375, 0.1875)))
        return 1;
    let bright = labpbr::opaque_material(float3(0.875, 0.4375, 0.21875), 0.4, 1.5, 0, 1, true);
    if (any(abs(bright.subsurface_albedo() - float3(1, 0.5, 0.25)) > 1e-6))
        return 2;
    let plain = labpbr::opaque_material(dark, 0.4, 1.5, 0, 0, true);
    if (any(plain.control != 0) || any(plain.subsurface_albedo() != dark))
        return 3;
    let sheet = labpbr::opaque_material(dark, 0, 1, 0, 0.5, true);
    let normal = float3(0, 0, 1);
    let vacuum = float4(1, 0, 0, 0);
    let front = openpbr::evaluate(MatchedIor(), sheet, normal, normal, normal, vacuum, vacuum);
    let back = openpbr::evaluate(MatchedIor(), sheet, normal, normal, -normal, vacuum, vacuum);
    if (any(abs(math::PI * front.response - dark) > 1e-6) ||
        any(abs(math::PI * back.response - 0.25 * dark) > 1e-6))
        return 4;
    // 厚 SSS 在匹配 IOR 的隔离条件下完全回到 Lambert。正面响应和 PDF 均有解析值。
    let thick = labpbr::opaque_material(dark, 0.4, 1, 0, 1, false);
    let diffuse = openpbr::evaluate(MatchedIor(), thick, normal, normal, normal, vacuum, vacuum);
    let opposite = openpbr::evaluate(MatchedIor(), thick, normal, normal, -normal, vacuum, vacuum);
    if (any(thick.control != 0) || any(abs(math::PI * diffuse.response - dark) > 1e-6) ||
        abs(math::PI * diffuse.pdf - 1.) > 1e-6 || any(opposite.response != 0) || opposite.pdf != 0)
        return 5;
    let coated = labpbr::opaque_material(dark, 0.4, 1.5, 0.25, 1, false);
    if (any(coated.surface != float4(1.5, 0.25, 0, 0)) ||
        any(coated.base_roughness != float4(dark, 0.4)))
        return 6;
    return 0;
}
