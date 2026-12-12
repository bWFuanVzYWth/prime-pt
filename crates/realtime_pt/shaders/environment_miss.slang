// miss 的输入复用未命中时无效的几何槽位；不扩大 MaterialHit，不传入吞吐或 BSDF。
func set_environment_query(inout MaterialHit hit, WavelengthSample sample, float pdf = 0.) {
    hit.endpoint.position = float3(sample.u, float(sample.hero), pdf);
}
// 只写 N 个有效槽位，不构造/回写九项临时数组。
// 命中分支只消费 closest-hit 写回的真实几何；miss 不承诺其余槽位的值。
func store_environment(inout MaterialHit hit, SpectralPacket value) {
#define F(i)                                                                                       \
    if (i < 3)                                                                                     \
        hit.endpoint.position[i % 3] = packet_lane(value, i);                                      \
    else if (i < 6)                                                                                \
        hit.endpoint.normal[i % 3] = packet_lane(value, i);                                        \
    else                                                                                           \
        hit.normal_or_extinction[i % 3] = packet_lane(value, i);
    PACKET_EACH(F)
#undef F
}
func load_environment(MaterialHit hit) -> SpectralPacket {
    SpectralPacket result = SpectralPacket(0.);
#define F(i)                                                                                       \
    packet_set(result, i,                                                                          \
               i < 3   ? hit.endpoint.position[i % 3]                                              \
               : i < 6 ? hit.endpoint.normal[i % 3]                                                \
                       : hit.normal_or_extinction[i % 3]);
    PACKET_EACH(F)
#undef F
    return result;
}
// 仅由 miss_main 调用。局部灯和回放的灰色天空共用一份 RGB 重建体；原生天空不经 RGB。
func evaluate_environment(inout MaterialHit hit) {
    let path = hit.status == PathStatus.Scatter;
    let input = hit.endpoint.position;
    let nm = spectral::wavelengths(input.x, uint(input.y));
    let direction = WorldRayDirection();
    let chord = direction - params.sun;
    // 普通 PT 的负 PDF 标记只排除圆盘，天空与所有阴影查询保持原有语义。
    let solar = !path || (input.z >= 0. && direction.y > params.air.horizon &&
                          dot(chord, chord) <= 2. * params.air.disk);
#if OFFLINE_PHOTONS
    let weight = path ? input.z : 1.;
#else
    let weight = path && input.z > 0. ? lighting::mis_weight(input.z, lighting::sun_pdf()) : 1.;
#endif
    SpectralPacket value = SpectralPacket(0.);
    if (hit.status == PathStatus.EmitterShadow || params.air.sky_scale == 0.) {
        let sky = path && direction.y > 0. ? 0.12 * saturate(params.sun.y * 8.) : 0.;
        let gray = sky + (solar ? params.air.simple_sun * weight : 0.);
        let rgb = hit.status == PathStatus.EmitterShadow ? hit.color : float3(gray);
        value = spectral::emission(rgb, nm);
    } else {
        if (path)
            value =
                spectral::native_spectrum(params.air.native_background(direction, params.sun), nm);
        if (solar)
            value = value + spectral::native_spectrum(params.air.solar_spectrum, nm) * weight;
    }
    store_environment(hit, value);
}
