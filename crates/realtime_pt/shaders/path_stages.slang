// 由 path_trace.slang 引入。阶段函数的返回值限定跨阶段保留的数据。
func path_sampler() -> sampling::CyclesPure {
#if ACCUMULATE
    return sampling::CyclesPure(DispatchRaysIndex().xy, params.frame, 0xc6c9dc26u ^ params.seed,
                                params.sample_group);
#else
    return sampling::CyclesPure(DispatchRaysIndex().xy, params.frame, 0xc6c9dc26u, 256);
#endif
}

// 阶段二：只消费已解码值。PBR 至多查询一次能量表；完整状态在此函数返回前结束。
func prepare_surface(MaterialHit hit, float3 view) -> PreparedSurface {
    PreparedSurface surface = {};
    surface.point = {hit.endpoint, hit.normal_or_extinction, view};
    if (hit.ior > 0.) {
        let material = labpbr::opaque_material(saturate(hit.color), hit.roughness, hit.ior,
                                               hit.metalness, hit.thin, true);
        EnergyLut energy = {};
        let frame = openpbr::kernel::frame_from_normal(surface.point.normal);
        surface.bsdf = openpbr::kernel::prepare_compact_opaque(
            energy, material.base_roughness.xyz, material.subsurface_albedo(), hit.roughness,
            hit.ior, hit.thin, hit.metalness, openpbr::kernel::to_local(frame, view));
    } else {
        surface.bsdf.color = hit.color;
    }
    // 导体不消费 SSS，但几何侧的薄层判定仍沿用解码值。
    surface.bsdf.subsurface = hit.thin;
    return surface;
}

// 阶段一：消耗距离与旧路径状态，不改变 medium。发光 MIS 必须先于下一跳更新。
func arrive_at_surface(MaterialHit hit, inout PathState path) -> float3 {
    if (any(path.medium.xyz > 0.))
        path.throughput *= exp(-path.medium.xyz * hit.distance);
    if (hit.intensity <= 0.)
        return 0.;
    return path.throughput * hit.color * hit.intensity *
           lighting::emission_weight(hit.endpoint, hit.area, hit.quad, hit.instance,
                                     path.previous_point, path.bsdf_pdf);
}

func shade_miss(float3 direction, float distance, PathState path) -> float3 {
    float3 sky = params.air.background(direction, params.sun);
    let chord = direction - params.sun;
    if (direction.y > params.air.horizon && dot(chord, chord) <= 2. * params.air.disk.w)
        sky +=
            params.air.disk.xyz *
            (path.bsdf_pdf > 0. ? lighting::power_weight(path.bsdf_pdf, lighting::sun_pdf()) : 1.);
    let attenuation = any(path.medium.xyz > 0.) ? exp(-path.medium.xyz * distance) : float3(1.);
    return path.throughput * sky * attenuation;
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
    if (!any(params.air.disk.xyz > 0.) ||
        (bsdf.subsurface <= 0. && dot(point.normal, params.sun) < -sqrt(2. * params.air.disk.w)))
        return work;
    work.wi = lighting::sun_direction(params.sun, sampler, domain);
    if (work.wi.y <= params.air.horizon)
        return work;
    work.density = lighting::sun_pdf();
    work.light = {pt::offset_origin(point.endpoint, work.wi), work.wi, params.air.disk.xyz,
                  lighting::FAR_DISTANCE};
    return work;
}

// 阶段四：只做算术展开/评估，无纹理或能量表读取；完整状态与坐标架不越过返回边界。
func evaluate_direct_response(PreparedSurface surface, float3 wi, float density, bool keep_sampling)
    -> float3 {
    let point = surface.point;
    let geometric = dot(point.endpoint.normal, point.view) < 0. ? -point.endpoint.normal
                                                                : point.endpoint.normal;
    if (dot(point.normal, wi) * dot(geometric, wi) <= 0. ||
        (surface.bsdf.subsurface <= 0. && dot(geometric, wi) <= 0.))
        return 0.;
    openpbr::kernel::SurfaceEvaluation e;
    if (surface.bsdf.ior > 0.) {
        let frame = openpbr::kernel::frame_from_normal(point.normal);
        let expanded = openpbr::kernel::expand_compact_opaque(surface.bsdf);
        let value =
            openpbr::kernel::opaque_evaluate(openpbr::kernel::to_local(frame, point.view),
                                             openpbr::kernel::to_local(frame, wi), expanded);
        e = openpbr::kernel::sanitize_surface_evaluation({value.response.value, value.pdf},
                                                         value.response.flags != 0);
    } else {
        e.pdf = brdf::lambertian_pdf(point.normal, wi);
        e.response = surface.bsdf.color * e.pdf;
    }
    return e.response * ((keep_sampling ? lighting::power_weight(density, e.pdf) : 1.) / density);
}

func prepare_shadow(uint family, PreparedSurface surface, PathState path,
                    sampling::CyclesPure sampler, uint domain, bool keep_sampling)
    -> lighting::ShadowSample {
    var work = sample_direct_family(family, surface, sampler, domain);
    if (work.density <= 0.)
        return {};
    work.light.contribution *=
        path.throughput * evaluate_direct_response(surface, work.wi, work.density, keep_sampling);
    if (any(path.medium.xyz > 0.)) {
        let distance =
            family == 0 ? work.light.limit * length(work.light.direction) : lighting::FAR_DISTANCE;
        work.light.contribution *= exp(-path.medium.xyz * distance);
    }
    return work.light;
}

// 阶段五：顺序消费两个灯族，共用评估代码及一个 ShadowSample。路径吞吐在两族结束前保持不变。
func shade_direct(PreparedSurface surface, PathState path, sampling::CyclesPure sampler,
                  uint bounce, inout float3 radiance) {
    [loop] for (uint family = 0; family < 2; ++family) {
        let light =
            prepare_shadow(family, surface, path, sampler, bounce << 3, bounce + 1 < MAX_BOUNCES);
        radiance += visible_light(light);
    }
}

// 阶段六：两族贡献已消费后才展开采样状态，更新下一跳的吞吐/PDF。随机维度保持不变。
func advance_surface(PreparedSurface surface, sampling::CyclesPure sampler, uint bounce,
                     inout PathState path, inout RayDesc ray) -> bool {
    let point = surface.point;
    let domain = bounce << 3;
    let uv = sampler.sample_2d(domain | BSDF_UV);
    float3 outgoing;
    float pdf;
    if (surface.bsdf.ior > 0.) {
        let frame = openpbr::kernel::frame_from_normal(point.normal);
        let expanded = openpbr::kernel::expand_compact_opaque(surface.bsdf);
        let scatter = openpbr::kernel::sample_opaque_marginal(
            openpbr::kernel::to_local(frame, point.view),
            float3(uv, sampler.sample_1d(domain | BSDF_COMPONENT)), expanded);
        let events = openpbr::kernel::to_bsdf_event_flags(scatter.response.flags);
        outgoing = (events & openpbr::DISCRETE) != 0 ? normalize(reflect(-point.view, point.normal))
                                                     : openpbr::kernel::to_world(frame, scatter.wo);
        let checked = openpbr::kernel::sanitize_surface_sample<true>(
            {outgoing, scatter.response.value, scatter.pdf, 1., events});
        let geometric = dot(point.endpoint.normal, point.view) < 0. ? -point.endpoint.normal
                                                                    : point.endpoint.normal;
        if (checked.event_flags == 0 ||
            !openpbr::kernel::geometric_event_support(geometric, point.view, outgoing, events)) {
            path.throughput = 0.;
            return false;
        }
        path.throughput *= checked.response / checked.pdf;
        pdf = (events & openpbr::DISCRETE) == 0 ? scatter.pdf : 0.;
    } else {
        outgoing = brdf::lambertian_sample(point.normal, uv);
        path.throughput *= surface.bsdf.color;
        pdf = brdf::lambertian_pdf(point.normal, outgoing);
    }
    ray.Origin = pt::offset_origin(point.endpoint, outgoing);
    ray.Direction = outgoing;
    ray.TMin = 0.;
    path.previous_point = point.endpoint.position;
    path.bsdf_pdf = pdf;
    return true;
}

func advance_dielectric(MaterialHit hit, sampling::CyclesPure sampler, uint bounce,
                        inout PathState path, inout RayDesc ray) {
    let normal =
        dot(ray.Direction, hit.endpoint.normal) < 0. ? hit.endpoint.normal : -hit.endpoint.normal;
    float3 outgoing, weight;
    if (dielectric::scatter(ray.Direction, normal, hit.ior / path.medium.w,
                            sampler.sample_1d((bounce << 3) | BSDF_COMPONENT), outgoing, weight))
        path.medium = float4(hit.normal_or_extinction, hit.ior);
    path.throughput *= weight;
    path.bsdf_pdf = 0.;
    ray.Origin = pt::offset_origin(hit.endpoint, outgoing);
    ray.Direction = outgoing;
    ray.TMin = 0.;
}
