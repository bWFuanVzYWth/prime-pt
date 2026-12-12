// 首面和普通反弹共用输运步骤。调用点定义着色提案与终止动作。
MaterialHit hit = {PathStatus.Scatter};
// 光柱叠加辐射，继续同一条射线，不改变遮挡、BSDF 或介质状态。
for (uint overlay = 0;; ++overlay) {
    hit.status = PathStatus.Scatter;
    hit.emission_mis = uint(path.bsdf_pdf > 0.);
    // 非空介质链之后 bsdf_pdf 已归零，负值仅通知 miss 保留天空、跳过太阳盘。
    let sky_only = SPECULAR_CHAIN != 0 && path.chain.replaces_disk();
    set_environment_query(hit, path.wavelength_sample, sky_only ? -1. : path.bsdf_pdf);
    trace_material(ray, hit);
    if (hit.status != PathStatus.Overlay || overlay == 31)
        break;
    radiance =
        radiance + path.throughput * stage_source(hit.color, path.wavelengths, 0) *
                       spectral::transmittance(path.extinction, path.wavelengths, hit.distance);
    ray.TMin = asfloat(asuint(hit.distance) + 1);
}
#if AB_VALIDATE
ab_record(ray, 0u, hit.distance);
#endif
if (hit.status == PathStatus.Miss) {
    radiance =
        radiance + path.throughput * load_environment(hit) *
                       spectral::transmittance(path.extinction, path.wavelengths, hit.distance);
    PATH_END;
}
if (hit.status == PathStatus.Overlay)
    PATH_END;
radiance = radiance + stage_arrival(hit, path);
if (hit.status == PathStatus.Dielectric) {
    if (SPECULAR_CHAIN != 0)
        path.chain.dielectric();
    stage_dielectric PATH_LANE(hit, sampler, bounce, path, ray);
} else {
    if (!stage_surface PATH_LANE(hit, sampler, bounce, path, ray, radiance))
        PATH_END;
}
if (bounce + 1 == MAX_BOUNCES || !any(path.throughput > 0.))
    PATH_END;
#if ACCUMULATE
let start = params.roulette_start;
#else
let start = ROULETTE_START;
#endif
if (bounce + 1 >= start) {
    let eta = path.medium_ior / initial_ior;
    let importance =
        saturate(float(SPECTRAL_CHANNELS) * packet_peak(path.throughput) * (eta * eta));
    let survival = ROULETTE_LINEAR != 0 ? importance : sqrt(importance);
    if (sampler.sample_1d((bounce << 3) | ROULETTE) >= survival)
        PATH_END;
    path.throughput = path.throughput / survival;
}
