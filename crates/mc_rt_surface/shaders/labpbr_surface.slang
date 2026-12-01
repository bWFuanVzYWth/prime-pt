module labpbr_surface;
import contract_surface;

namespace labpbr {
/// 从命中处已过滤、调色后的线性底色构造不透明 OpenPBR 材料。各参数满足 OpenPBR 的输入域，
/// subsurface 直接取 MERS alpha。只有模型允许薄层散射时才重新解释薄层颜色。
public func opaque_material(color : float3, roughness : float, ior : float, metalness : float,
                            subsurface : float, thin_surface : bool) -> openpbr::Material {
    var material : openpbr::Material = {};
    material.base_roughness = float4(color, roughness);
    // TODO(离线渲染)：厚 SSS 走体内散射；实时渲染沿用下面的漫反射回退。
    // 厚度未知或已知为厚的面将 SSS 份额交给同底色的漫反射，保留表面镜面层。
    let thin_subsurface = thin_surface ? subsurface : 0.;
    material.surface = float4(ior, metalness, thin_subsurface, 0);
    if (thin_subsurface > 0) {
        // 薄层将 2/3 能量分给反射。底色表示期望的反射颜色，反推反照率并等比封顶。
        let peak = max(color.x, max(color.y, color.z));
        material.set_subsurface_albedo(saturate(color * (1.5 / max(1.0, 1.5 * peak))));
    }
    return material;
}
} // namespace labpbr
