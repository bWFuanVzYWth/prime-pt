import view_fog_packet;

// 光谱投影已由 Fog 完成；PT 结束时才读取，不让雾状态跨表面或阴影查询。
func apply_view_fog(SpectralPacket radiance) -> SpectralPacket {
#if SPECTRAL_SAMPLES_PER_DISPATCH == 1
    if (params.view_fog_enabled != 0) {
        let pixel = DispatchRaysIndex().xy;
        let fog = load_fog_packet(params.view_fog, pixel.y * DispatchRaysDimensions().x + pixel.x);
        return radiance * fog.transmission + fog.light;
    }
#endif
    return radiance;
}
