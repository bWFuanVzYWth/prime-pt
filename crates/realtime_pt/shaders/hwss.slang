// SPDX-License-Identifier: GPL-3.0-only AND Apache-2.0 AND BSD-3-Clause
/// 共享几何的3..9波长传输与RGB重建边界。
module hwss;
import rgb_spectrum;
import visible_wavelengths;
import atmosphere_spectrum;
import spectrum_packet;
import color;
#include "spectrum_config.slangh"
[[vk::binding(21, 0)]] Texture3D<float4> spectrum_coefficients;
[[vk::binding(22, 0)]] StructuredBuffer<float4> spectrum_observer;
[[vk::binding(23, 0)]] SamplerState spectrum_sampler;
[[vk::binding(24, 0)]] Texture2D<float4> spectrum_lookup;
namespace spectral {
func observer(float nm) -> float4 {
    return spectrum_lookup.SampleLevel(
        spectrum_sampler, float2((clamp(nm - 360., 0., 470.) + 0.5) / 2048., 0.5 / 8.), 0);
}
/// 会话独占的系数资源；全部波长共享一次系数查询。
public struct Lut : color::spectrum::IRgbSpectrumLut {
    /// 硬件三线性查询系数。
    public func coefficients(float3 uvw) -> float3 {
        return spectrum_coefficients.SampleLevel(spectrum_sampler, uvw, 0).xyz;
    }
    /// RGB灯沿用D65。
    public func illuminant(float nm) -> float {
        return observer(nm).w;
    }
};
// 硬件插值仅作逆CDF定位引导；实际波长由同一分段线性PDF求逆，不把近似分位表当真实PDF。
func inverse_guide(float u, uint row) -> float4 {
    return spectrum_lookup.SampleLevel(
        spectrum_sampler, float2((u * 2047. + 0.5) / 2048., (float(row) + 0.5) / 8.), 0);
}
func interval(uint bin, uint distribution) -> float4 {
    return spectrum_lookup.Load(int3(bin, 3u + distribution, 0));
}
// 上半区CDF以负尾积分编码；保留-0的符号，端点1也能稳定相减。
func cdf_delta(float u, float encoded) -> float {
    return (asuint(encoded) & 0x80000000u) != 0 ? (u - 1.) - encoded : u - encoded;
}
func invert_cdf(float u, float guide, uint distribution) -> float {
    var bin = min(uint(max(guide - 360., 0.)), 469u);
    var data = interval(bin, distribution);
    if (cdf_delta(u, data.x) < 0. || cdf_delta(u, data.w) >= 0.) {
        bin = uint(clamp(int(bin) + (cdf_delta(u, data.x) < 0. ? -1 : 1), 0, 469));
        data = interval(bin, distribution);
        if (cdf_delta(u, data.x) < 0. || cdf_delta(u, data.w) >= 0.) {
            // 极少数尾部落入较宽的分位区间；有界二分兜底，不能夹取错误CDF区间。
            uint lo = 0, hi = 470;
            [loop] for (uint step = 0; step < 9 && lo < hi; ++step) {
                let mid = (lo + hi) / 2u;
                if (cdf_delta(u, interval(mid, distribution).w) >= 0.)
                    lo = mid + 1u;
                else
                    hi = mid;
            }
            bin = min(lo, 469u);
            data = interval(bin, distribution);
        }
    }
    let area = max(cdf_delta(u, data.x), 0.);
    let dy = data.z - data.y;
    let denominator = data.y + sqrt(max(data.y * data.y + 2. * dy * area, 0.));
    let t = 2. * area / max(denominator, 1e-30);
    return 360. + float(bin) + saturate(t);
}
func sampling_pdf(float nm, uint distribution) -> float {
    let x = clamp(nm - 360., 0., 470.);
    let bin = min(uint(x), 469u);
    let data = interval(bin, distribution);
    // 一次texel读取同时得到端点，比两个buffer读取更紧凑，并避免硬件权重量化造成PDF失配。
    return lerp(data.y, data.z, x - float(bin));
}
// PBRT-v4 5f7a606 util/spectrum.h::SampledWavelengths::SampleVisible 的 CDF 循环移位：
// https://github.com/mmp/pbrt-v4/blob/5f7a606/src/pbrt/util/spectrum.h
// 默认 N=6 是实测选择（PBRT 默认4）；RBA 2009 §5.4 Eq.(8) 的 PDF/逆 CDF 在引擎
// color/shaders/visible_wavelengths.slang。与 HWSS 2014 原始波长空间等距移位须区分。
func wavelength(float u, uint lane) -> float {
    let up = frac(u + float(lane) / float(SPECTRAL_CHANNELS));
#if SPECTRAL_STRATEGY == 0
    return 360. + 470. * up;
#elif SPECTRAL_STRATEGY == 1
    return color::spectrum::sample_visible_wavelength(up);
#elif SPECTRAL_STRATEGY == 3
    return invert_cdf(up, inverse_guide(up, 1u).w, 3u);
#elif SPECTRAL_STRATEGY == 4
    return invert_cdf(up, inverse_guide(up, 2u).x, 4u);
#else
    return 0.;
#endif
}
/// 整组三基色按相同CDF相位分层；其余策略使用共同CDF的完整XYZ估计。
public func wavelengths(float u, uint hero = 0u) -> SpectralPacket {
    SpectralPacket result = SpectralPacket(0.);
#if SPECTRAL_STRATEGY == 2
#define GROUP(g)                                                                                   \
    {                                                                                              \
        let up = frac(u + float(g + hero / 3u) / float(SPECTRAL_CHANNELS / 3));                    \
        let guide = inverse_guide(up, 1u).xyz;                                                     \
        let nm = float3(invert_cdf(up, guide.x, 0u), invert_cdf(up, guide.y, 1u),                  \
                        invert_cdf(up, guide.z, 2u));                                              \
        packet_set(result, 3 * g, nm[hero % 3u]);                                                  \
        packet_set(result, 3 * g + 1, nm[(hero + 1u) % 3u]);                                       \
        packet_set(result, 3 * g + 2, nm[(hero + 2u) % 3u]);                                       \
    }
    GROUP(0)
#if SPECTRAL_CHANNELS >= 6
    GROUP(1)
#endif
#if SPECTRAL_CHANNELS >= 9
    GROUP(2)
#endif
#undef GROUP
#else
#define F(i) packet_set(result, i, wavelength(u, i));
    PACKET_EACH(F)
#undef F
#endif
    return result;
}
/// RGB为线性Rec.2020反射率；仅查表一次。
public func reflectance(float3 rgb, SpectralPacket nm) -> SpectralPacket {
    let coefficients = color::spectrum::reflectance_coefficients(Lut(), saturate(rgb));
    SpectralPacket result = SpectralPacket(0.);
#define F(i)                                                                                       \
    packet_set(result, i, color::spectrum::evaluate_reflectance(coefficients, packet_lane(nm, i)));
    PACKET_EACH(F)
#undef F
    return result;
}
/// 与波长无关的消光/无界系数表示，16 B FP32；不乘照明体，不保存查表资源。
public struct CoefficientSpectrum {
    public float3 polynomial;
    public float scale;
};
/// 查表一次后只保留三项多项式与尺度；黑色保持精确零，不能以 epsilon 代替。
public func unbounded_coefficients(float3 rgb) -> CoefficientSpectrum {
    if (!any(rgb > 0.))
        return {float3(0.), 0.};
    let scale = 2. * max(1e-4, max(rgb.x, max(rgb.y, rgb.z)));
    return {color::spectrum::reflectance_coefficients(Lut(), saturate(rgb / scale)), scale};
}
/// 按需展开无界系数，逐 lane 算术与原 coefficient 相同。
public func evaluate_coefficient(CoefficientSpectrum value, SpectralPacket nm) -> SpectralPacket {
    SpectralPacket result = SpectralPacket(0.);
#define F(i)                                                                                       \
    packet_set(result, i,                                                                          \
               color::spectrum::evaluate_reflectance(value.polynomial, packet_lane(nm, i)) *       \
                   value.scale);
    PACKET_EACH(F)
#undef F
    return result;
}
/// 非负无界系数，不乘照明体。
public func coefficient(float3 rgb, SpectralPacket nm) -> SpectralPacket {
    return evaluate_coefficient(unbounded_coefficients(rgb), nm);
}
/// 空气是精确恒等输运，不展开六通道或执行 exp；其余介质保持原来的 Beer 衰减。
public func transmittance(CoefficientSpectrum extinction, SpectralPacket nm, float distance)
    -> SpectralPacket {
    if (extinction.scale == 0.)
        return SpectralPacket(1.);
    return exp(-evaluate_coefficient(extinction, nm) * distance);
}
/// RGB发光体重建谱乘D65；原生大气不走此入口。
/// 太空太阳也使用同一D65参考；最终传感器不再额外适应白点。
public func emission(float3 rgb, SpectralPacket nm) -> SpectralPacket {
    let power = coefficient(max(rgb, 0.), nm);
    SpectralPacket result = SpectralPacket(0.);
#define F(i) packet_set(result, i, packet_lane(power, i) * observer(packet_lane(nm, i)).w);
    PACKET_EACH(F)
#undef F
    return result;
}
/// 八节点保存完整多重散射辐亮度；先重建传输系数，再乘完整D65谱，不经过RGB压缩。
/// 必须除以求解使用的同一太阳源谱；直接log-log插值D65辐亮度会重新引入白点误差。
public func native_spectrum(atmosphere::Spectrum values, SpectralPacket nm) -> SpectralPacket {
    atmosphere::Spectrum source = {spectrum_observer[472], spectrum_observer[473]};
    let scale = spectrum_observer[471].x * spectrum_observer[471].y;
    SpectralPacket result = SpectralPacket(0.);
#define F(i)                                                                                       \
    {                                                                                              \
        let wavelength = packet_lane(nm, i);                                                       \
        packet_set(result, i,                                                                      \
                   atmosphere::solar_transfer(values, source, wavelength) *                        \
                       observer(wavelength).w * scale);                                            \
    }
    PACKET_EACH(F)
#undef F
    return result;
}
/// Fog 投影共享波长区间、零谱判定与太阳归一化；原生八节点值只在该阶段内存活。
public func project_atmosphere_transport(atmosphere::Spectrum light, atmosphere::Spectrum tau,
                                         SpectralPacket nm, out SpectralPacket transmission,
                                         out SpectralPacket radiance) {
    atmosphere::Spectrum source = {spectrum_observer[472], spectrum_observer[473]};
    atmosphere::Spectrum transfer = {light.low / source.low, light.high / source.high};
    let scale = spectrum_observer[471].x * spectrum_observer[471].y;
    let has_tau = any(tau.low > 0.) || any(tau.high > 0.);
    let has_light = any(transfer.low > 0.) || any(transfer.high > 0.);
    transmission = SpectralPacket(1.);
    radiance = SpectralPacket(0.);
#define F(i)                                                                                       \
    {                                                                                              \
        let wavelength = packet_lane(nm, i);                                                       \
        let interval = atmosphere::spectrum_interval(wavelength);                                  \
        if (has_tau)                                                                               \
            packet_set(transmission, i,                                                            \
                       exp(-atmosphere::interpolate_nonzero_spectrum(tau, interval)));             \
        if (has_light)                                                                             \
            packet_set(radiance, i,                                                                \
                       atmosphere::interpolate_nonzero_spectrum(transfer, interval) *              \
                           observer(wavelength).w * scale);                                        \
    }
    PACKET_EACH(F)
#undef F
}
func sensor_weight(float nm, uint lane) -> float3 {
#if SPECTRAL_STRATEGY == 0
    return 470. * observer(nm).xyz;
#elif SPECTRAL_STRATEGY == 1
    return observer(nm).xyz / color::spectrum::visible_wavelength_pdf(nm);
#elif SPECTRAL_STRATEGY == 3
    return observer(nm).xyz / sampling_pdf(nm, 3u);
#elif SPECTRAL_STRATEGY == 4
    return observer(nm).xyz / sampling_pdf(nm, 4u);
#else
    return 0.;
#endif
}
/// radiance已含1/N及方向路径混合密度；太阳和RGB灯共用D65，直接CIE积分后转BT.709。
public func to_linear_bt709(SpectralPacket radiance, SpectralPacket nm, uint hero = 0u) -> float3 {
    float3 xyz = 0.;
#if SPECTRAL_STRATEGY == 2
    // 先在寄存器中累加三分量，最后只读三次常量；无需逐波长读取配色函数或PDF。
    float3 power = 0.;
#define F(i) power[i % 3] += 3. * packet_lane(radiance, i);
    PACKET_EACH(F)
#undef F
    xyz = power.x * spectrum_observer[474u + hero % 3u].xyz +
          power.y * spectrum_observer[474u + (hero + 1u) % 3u].xyz +
          power.z * spectrum_observer[474u + (hero + 2u) % 3u].xyz;
#else
#define F(i) xyz += packet_lane(radiance, i) * sensor_weight(packet_lane(nm, i), i);
    PACKET_EACH(F)
#undef F
#endif
    return float3(dot(xyz, float3(3.2409699419, -1.5373831776, -0.4986107603)),
                  dot(xyz, float3(-0.9692436363, 1.8759675015, 0.0415550574)),
                  dot(xyz, float3(0.0556300797, -0.2039769589, 1.0569715142)));
}
/// 由采样键消费同一波长包；PBRT 复用 CDF 值求 PDF，其余策略保持原求积规则。
public func sampled_to_linear_bt709(SpectralPacket radiance, SpectralPacket nm, float u,
                                    uint hero = 0u) -> float3 {
#if SPECTRAL_STRATEGY == 1
    float3 xyz = 0.;
#define F(i)                                                                                       \
    {                                                                                              \
        let up = frac(u + float(i) / float(SPECTRAL_CHANNELS));                                    \
        let weight = observer(packet_lane(nm, i)).xyz / color::spectrum::visible_sample_pdf(up);   \
        xyz += packet_lane(radiance, i) * weight;                                                  \
    }
    PACKET_EACH(F)
#undef F
    return float3(dot(xyz, float3(3.2409699419, -1.5373831776, -0.4986107603)),
                  dot(xyz, float3(-0.9692436363, 1.8759675015, 0.0415550574)),
                  dot(xyz, float3(0.0556300797, -0.2039769589, 1.0569715142)));
#else
    return to_linear_bt709(radiance, nm, hero);
#endif
}
/// 仅归一化整条路径的方向密度，不重复计入波长PDF。
/// HWSS 2014 §3.2 的路径采样技术混合（https://doi.org/10.1111/cgf.12419）：
/// posterior逐跳累乘各lane条件PDF再归一化，保留整条路径的相对密度，不能每跳重置为1/N。
public func advance_density(inout SpectralPacket posterior, SpectralPacket pdf) -> float {
    let density = dot(posterior, pdf);
    if (density > 0.)
        posterior = posterior * pdf / density;
    return density;
}
} // namespace spectral
