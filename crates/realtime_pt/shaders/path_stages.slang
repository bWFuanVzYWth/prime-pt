// 由 path_trace.slang 引入。阶段函数的返回值限定跨阶段保留的数据。
func path_sampler(uint frame) -> sampling::CyclesPure {
#if ACCUMULATE
    return sampling::CyclesPure(DispatchRaysIndex().xy, frame, 0xc6c9dc26u ^ params.seed,
                                params.sample_group);
#else
    return sampling::CyclesPure(DispatchRaysIndex().xy, frame, 0xc6c9dc26u, 256);
#endif
}
func path_sampler() -> sampling::CyclesPure {
    return path_sampler(params.frame);
}

// 阶段二：只消费已解码值。PBR 至多查询一次能量表；完整状态在此函数返回前结束。
func prepare_surface(MaterialHit hit, float3 view, SpectralPacket nm) -> PreparedSurface {
    PreparedSurface surface = {};
    surface.point = {hit.endpoint, hit.normal_or_extinction, view};
    let base = saturate(hit.color);
    let color = spectral::reflectance(base, nm);
    if (hit.ior > 0.) {
        let sss = hit.thin > 0. && hit.metalness < 1.
                      ? spectral::reflectance(
                            saturate(base * openpbr::kernel::mers_subsurface_scale(base)), nm)
                      : SpectralPacket(0);
        let frame = openpbr::kernel::frame_from_normal(surface.point.normal);
        surface.bsdf =
            openpbr::hwss::prepare(EnergyLut(), color, sss, hit.roughness, hit.ior, hit.metalness,
                                   hit.thin, openpbr::kernel::to_local(frame, view));
    } else
        surface.bsdf.color = color;
    surface.bsdf.subsurface = hit.thin;
    return surface;
}

func shade_miss(float3 direction, float distance, PathState path) -> SpectralPacket {
    var sky = params.air.background_spectrum(direction, params.sun, path.wavelengths);
    let chord = direction - params.sun;
    if (direction.y > params.air.horizon && dot(chord, chord) <= 2. * params.air.disk)
        sky = sky + params.air.sun_spectrum(path.wavelengths) *
                        (path.bsdf_pdf > 0.
                             ? lighting::power_weight(path.bsdf_pdf, lighting::sun_pdf())
                             : 1.);
    return path.throughput * sky * exp(-path.extinction * distance);
}
