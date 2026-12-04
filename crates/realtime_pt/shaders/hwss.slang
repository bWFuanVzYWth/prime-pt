// SPDX-License-Identifier: GPL-3.0-only AND Apache-2.0 AND BSD-3-Clause
/// 四波长HWSS与RGB重建边界。算法见 Wilkie et al. 2014, doi:10.1111/cgf.12419。
module hwss;
import rgb_spectrum;
import visible_wavelengths;
import color;
[[vk::binding(21, 0)]] Texture3D<float4> spectrum_coefficients;
[[vk::binding(22, 0)]] StructuredBuffer<float4> spectrum_observer;
[[vk::binding(23, 0)]] SamplerState spectrum_sampler;

namespace spectral {
func observer(float nm) -> float4 {
    let x = clamp(nm - 360., 0., 470.);
    let i = min(uint(x), 469u);
    return lerp(spectrum_observer[i], spectrum_observer[i + 1u], x - float(i));
}
/// 当前光追会话持有的重建资源适配器。
public struct Lut : color::spectrum::IRgbSpectrumLut {
    /// 线性夹取查询一次full-f32多项式系数。
    public func coefficients(float3 uvw) -> float3 {
        return spectrum_coefficients.SampleLevel(spectrum_sampler, uvw, 0).xyz;
    }
    /// 与原重建算法相同的归一化D65。
    public func illuminant(float nm) -> float {
        return observer(nm).w;
    }
};
/// PBRT 的可见波长分布，四通道在 CDF 空间循环移位；路径中途不更换。
public func wavelengths(float u) -> float4 {
    return color::spectrum::sample_visible_wavelengths(u);
}
/// 一次系数查询供四lane求值；RGB须为线性Rec.2020反射率。
public func reflectance(float3 rgb, float4 nm) -> float4 {
    return color::spectrum::evaluate_reflectance(
        color::spectrum::reflectance_coefficients(Lut(), saturate(rgb)), nm);
}
/// 吸收等非负无界系数；不乘照明体。
public func coefficient(float3 rgb, float4 nm) -> float4 {
    if (!any(rgb > 0.))
        return 0.;
    let scale = 2. * max(1e-4, max(rgb.x, max(rgb.y, rgb.z)));
    return reflectance(rgb / scale, nm) * scale;
}
/// 仅RGB灯光走此边界，重建谱乘D65；原生大气不得调用此入口。
public func emission(float3 rgb, float4 nm) -> float4 {
    return coefficient(max(rgb, 0.), nm) *
           float4(observer(nm.x).w, observer(nm.y).w, observer(nm.z).w, observer(nm.w).w);
}
func native_at(float4 values, float nm) -> float {
    if (!any(values > 0.))
        return 0.;
    let i = nm < 510. ? 0u : nm < 580. ? 1u : 2u;
    let nodes = float4(450., 510., 580., 650.);
    let t = log(nm / nodes[i]) / log(nodes[i + 1u] / nodes[i]);
    // 原生四节点的log-log插值；两端沿最近谱斜率外推，不经过颜色矩阵。
    return max(exp(lerp(log(max(values[i], 1e-30)), log(max(values[i + 1u], 1e-30)), t)) - 1e-30,
               0.);
}
/// 大气原生450/510/580/650 nm谱密度，直接在波长轴插值；乘Y积分仅转换物理/相对单位。
public func native_spectrum(float4 values, float4 nm) -> float4 {
    return float4(native_at(values, nm.x), native_at(values, nm.y), native_at(values, nm.z),
                  native_at(values, nm.w)) *
           spectrum_observer[471].x;
}
/// CIE积分后应用固定观看白点与显示原色；Earth以太空太阳为白，simple以D65为白。
/// radiance已含1/4及方向混合密度归一化；此处只补偿波长PDF，白平衡仍仅作用于传感器。
public func to_linear_bt709(float4 radiance, float4 nm, bool solar_white) -> float3 {
    let weighted = radiance / color::spectrum::visible_wavelengths_pdf(nm);
    let xyz = weighted.x * observer(nm.x).xyz + weighted.y * observer(nm.y).xyz +
              weighted.z * observer(nm.z).xyz + weighted.w * observer(nm.w).xyz;
    if (solar_white)
        return float3(dot(spectrum_observer[472].xyz, xyz), dot(spectrum_observer[473].xyz, xyz),
                      dot(spectrum_observer[474].xyz, xyz));
    return float3(dot(xyz, float3(3.2409699419, -1.5373831776, -0.4986107603)),
                  dot(xyz, float3(-0.9692436363, 1.8759675015, 0.0415550574)),
                  dot(xyz, float3(0.0556300797, -0.2039769589, 1.0569715142)));
}
/// 每个lane保存整条已采样路径的相对密度；归一化避免长路径的乘积下溢。
/// posterior只保存CDF移位技术的方向密度比例；波长PDF在传感器单独补偿，不能重复计入。
public func advance_density(inout float4 posterior, float4 pdf) -> float {
    let density = dot(posterior, pdf);
    if (density > 0.)
        posterior = posterior * pdf / density;
    return density;
}
} // namespace spectral
