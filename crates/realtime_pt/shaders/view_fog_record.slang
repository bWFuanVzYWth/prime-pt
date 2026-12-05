import atmosphere_view_fog;
import atmosphere_spectrum;

// 路径查询结束后一次消费 64 B 记录；不改变轮盘赌，不让雾状态跨 PT 的表面或阴影查询。
func apply_view_fog(SpectralPacket radiance, SpectralPacket wavelengths) -> SpectralPacket {
#if SPECTRAL_SAMPLES_PER_DISPATCH == 1
    if (params.view_fog_enabled != 0) {
        let pixel = DispatchRaysIndex().xy;
        let fog = atmosphere::load_view_fog(params.view_fog,
                                            pixel.y * DispatchRaysDimensions().x + pixel.x);
        SpectralPacket transmission = SpectralPacket(1.);
#define F(i)                                                                                       \
    packet_set(transmission, i,                                                                    \
               exp(-atmosphere::interpolate_spectrum(fog.tau, packet_lane(wavelengths, i))));
        PACKET_EACH(F)
#undef F
        return radiance * transmission + spectral::native_spectrum(fog.light, wavelengths) *
                                             ((fog.sky ? -1. : 1.) / float(SPECTRAL_CHANNELS));
    }
#endif
    return radiance;
}
