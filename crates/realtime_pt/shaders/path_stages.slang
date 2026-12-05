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

// 阶段一：消耗距离与旧路径状态，不改变 medium。发光 MIS 必须先于下一跳更新。
func arrive_at_surface(MaterialHit hit, inout PathState path) -> SpectralPacket {
    path.throughput = path.throughput * exp(-path.extinction * hit.distance);
    if (hit.intensity <= 0.)
        return SpectralPacket(0.);
    return path.throughput * spectral::emission(hit.color * hit.intensity, path.wavelengths) *
           lighting::emission_weight(hit.endpoint, hit.area, hit.quad, hit.instance,
                                     path.previous_point, path.bsdf_pdf);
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

// 阶段三的临时工作：选点、读一个灯的资源；此时尚无展开的 BSDF。
func sample_direct_family(uint family, PreparedSurface surface, sampling::CyclesPure sampler,
                          uint domain) -> DirectLightWork {
    DirectLightWork work = {};
    let point = surface.point;
    let bsdf = surface.bsdf;
    if (bsdf.ior > 0. && bsdf.metalness == 1. && bsdf.alpha < 1e-4)
        return work;
    if (family == 0) {
        work.density = lighting::sample_local(point.endpoint, sampler, domain, work.light, work.wi);
        return work;
    }
    if (params.air.sun_enabled == 0. ||
        (bsdf.subsurface <= 0. && dot(point.normal, params.sun) < -sqrt(2. * params.air.disk)))
        return work;
    work.wi = lighting::sun_direction(params.sun, sampler, domain);
    if (work.wi.y <= params.air.horizon)
        return work;
    work.density = lighting::sun_pdf();
    work.light = {pt::offset_origin(point.endpoint, work.wi), work.wi, float3(1.),
                  lighting::FAR_DISTANCE};
    return work;
}

// 阶段四：只做算术展开/评估，无纹理或能量表读取；完整状态与坐标架不越过返回边界。
func evaluate_direct_response(PreparedSurface surface, float3 wi, float density,
                              SpectralPacket posterior, bool keep_sampling) -> SpectralPacket {
    let point = surface.point;
    let geometric = dot(point.endpoint.normal, point.view) < 0. ? -point.endpoint.normal
                                                                : point.endpoint.normal;
    if (dot(point.normal, wi) * dot(geometric, wi) <= 0. ||
        (surface.bsdf.subsurface <= 0. && dot(geometric, wi) <= 0.))
        return SpectralPacket(0.);
    let frame = openpbr::kernel::frame_from_normal(point.normal);
    let value = openpbr::hwss::evaluate(openpbr::kernel::to_local(frame, point.view),
                                        openpbr::kernel::to_local(frame, wi), surface.bsdf);
    let pdf = dot(posterior, value.pdf);
    return value.response * ((keep_sampling ? lighting::power_weight(density, pdf) : 1.) / density);
}

func prepare_shadow(uint family, PreparedSurface surface, PathState path,
                    sampling::CyclesPure sampler, uint domain, bool keep_sampling)
    -> SpectralShadow {
    let work = sample_direct_family(family, surface, sampler, domain);
    if (work.density <= 0.)
        return {};
    let emission = family == 0 ? spectral::emission(work.light.contribution, path.wavelengths)
                               : params.air.sun_spectrum(path.wavelengths);
    let distance =
        family == 0 ? work.light.limit * length(work.light.direction) : lighting::FAR_DISTANCE;
    return {work.light.origin, work.light.direction,
            emission * path.throughput *
                evaluate_direct_response(surface, work.wi, work.density, path.pdf_weights,
                                         keep_sampling) *
                exp(-path.extinction * distance),
            work.light.limit};
}

// 阶段五：顺序消费两个灯族，共用评估代码及一个 ShadowSample。路径吞吐在两族结束前保持不变。
func shade_direct(PreparedSurface surface, PathState path, sampling::CyclesPure sampler,
                  uint bounce, inout SpectralPacket radiance) {
    [loop] for (uint family = 0; family < 2; ++family) {
        let light =
            prepare_shadow(family, surface, path, sampler, bounce << 3, bounce + 1 < MAX_BOUNCES);
        radiance = radiance + visible_light(light);
    }
}

// 阶段六：两族贡献已消费后才展开采样状态，更新下一跳的吞吐/PDF。随机维度保持不变。
func advance_surface(PreparedSurface surface, sampling::CyclesPure sampler, uint bounce,
                     inout PathState path, inout RayDesc ray) -> bool {
    let point = surface.point;
    let domain = bounce << 3;
    let frame = openpbr::kernel::frame_from_normal(point.normal);
    let scatter = openpbr::hwss::sample(
        openpbr::kernel::to_local(frame, point.view),
        float3(sampler.sample_2d(domain | BSDF_UV), sampler.sample_1d(domain | BSDF_COMPONENT)),
        surface.bsdf);
    let events = openpbr::kernel::to_bsdf_event_flags(scatter.value.flags);
    let outgoing = (events & openpbr::DISCRETE) != 0
                       ? normalize(reflect(-point.view, point.normal))
                       : openpbr::kernel::to_world(frame, scatter.direction);
    let geometric = dot(point.endpoint.normal, point.view) < 0. ? -point.endpoint.normal
                                                                : point.endpoint.normal;
    if (events == 0 || !all(isfinite(scatter.value.response)) || any(scatter.value.response < 0.) ||
        !all(isfinite(scatter.value.pdf)) || !all(isfinite(outgoing)) ||
        !openpbr::kernel::geometric_event_support(geometric, point.view, outgoing, events))
        return false;
    // HWSS平衡N种波长提案：posterior是完整方向路径密度的归一化比例，不是lane算术平均。
    let density = spectral::advance_density(path.pdf_weights, scatter.value.pdf);
    if (!(density > 0.))
        return false;
    path.throughput = path.throughput * scatter.value.response / density;
    path.bsdf_pdf = (events & openpbr::DISCRETE) == 0 ? density : 0.;
    path.previous_point = point.endpoint.position;
    ray.Origin = pt::offset_origin(point.endpoint, outgoing);
    ray.Direction = outgoing;
    ray.TMin = 0.;
    return true;
}

func advance_dielectric(MaterialHit hit, sampling::CyclesPure sampler, uint bounce,
                        inout PathState path, inout RayDesc ray) {
    let normal =
        dot(ray.Direction, hit.endpoint.normal) < 0. ? hit.endpoint.normal : -hit.endpoint.normal;
    float3 outgoing, weight;
    if (dielectric::scatter(ray.Direction, normal, hit.ior / path.medium_ior,
                            sampler.sample_1d((bounce << 3) | BSDF_COMPONENT), outgoing, weight)) {
        path.extinction = spectral::coefficient(hit.normal_or_extinction, path.wavelengths);
        path.medium_ior = hit.ior;
    }
    path.throughput = path.throughput * weight.x;
    path.bsdf_pdf = 0.;
    ray.Origin = pt::offset_origin(hit.endpoint, outgoing);
    ray.Direction = outgoing;
    ray.TMin = 0.;
}
