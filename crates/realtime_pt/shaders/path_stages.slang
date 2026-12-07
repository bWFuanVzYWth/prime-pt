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
#if defined(AB_FIXED_SAMPLE)
    return path_sampler(AB_FIXED_SAMPLE);
#else
    return path_sampler(params.frame);
#endif
}
// PT 与 Fog 使用相同维度和同一样本编号；分支、阴影与反弹不推进波长样本。
func wavelength_sample(sampling::CyclesPure sampler) -> WavelengthSample {
    let hero =
        SPECTRAL_STRATEGY == 2
            ? min(uint(sampler.sample_1d(0x40000002u) * SPECTRAL_CHANNELS), SPECTRAL_CHANNELS - 1u)
            : 0u;
    return {sampler.sample_1d(0x40000001u), hero};
}

// 阶段二：只消费已解码值。PBR 至多查询一次能量表；完整状态在此函数返回前结束。
func prepare_surface(MaterialHit hit, float3 view, SpectralPacket nm) -> PreparedSurface {
    PreparedSurface surface = {};
    surface.point = {hit.endpoint, hit.normal_or_extinction, view};
    let base = saturate(hit.color);
    SpectralPacket color = SpectralPacket(0.), sss = SpectralPacket(0.);
    let has_sss = hit.ior > 0. && hit.thin > 0. && hit.metalness < 1.;
    // 一份重建体服务基底与次表面；查表/逆 smoothstep 不随两个调用点复制。
    [loop] for (uint slot = 0; slot < 2; ++slot) {
        if (slot == 1 && !has_sss)
            continue;
        let rgb = slot == 0 ? base : saturate(base * openpbr::kernel::mers_subsurface_scale(base));
        let value = spectral::reflectance(rgb, nm);
        if (slot == 0)
            color = value;
        else
            sss = value;
    }
    if (hit.ior > 0.) {
        let frame = openpbr::kernel::frame_from_normal(surface.point.normal);
        surface.bsdf =
            openpbr::hwss::prepare(EnergyLut(), color, sss, hit.roughness, hit.ior, hit.metalness,
                                   hit.thin, openpbr::kernel::to_local(frame, view));
    } else
        surface.bsdf.color = color;
    surface.bsdf.subsurface = hit.thin;
    return surface;
}
