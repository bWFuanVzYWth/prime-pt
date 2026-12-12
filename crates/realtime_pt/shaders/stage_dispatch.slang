// 调度侧不准备 BSDF，不遍历灯树，不展开光源谱。材质调用完成后才进入阴影 TraceRay。
func stage_source(float3 rgb, SpectralPacket nm, uint kind) -> SpectralPacket {
    SourceCall data = {};
    data.nm = nm;
    data.rgb = rgb;
    data.kind = kind;

#if AB_INLINE & 64
    execute_source(data);
#else
    CallShader(STAGE_SOURCE, data);
#endif

    return data.value;
}
func stage_arrival(MaterialHit hit, inout PathState path) -> SpectralPacket {
    path.throughput =
        path.throughput * spectral::transmittance(path.extinction, path.wavelengths, hit.distance);
    if (hit.intensity <= 0.)
        return SpectralPacket(0.);
    float weight = 1.;
    if (path.bsdf_pdf > 0.) {
        EmissionMisCall data = {hit.endpoint,        hit.area,      hit.quad, hit.instance,
                                path.previous_point, path.bsdf_pdf, 1.};

#if AB_INLINE & 4
        execute_mis(data);
#else
        CallShader(STAGE_EMISSION_MIS, data);
#endif

        weight = data.weight;
    }
    return path.throughput * stage_source(hit.color * hit.intensity, path.wavelengths, 0) * weight;
}
func stage_dielectric<let primary_lane : int = -1>(MaterialHit hit, sampling::CyclesPure rng,
                                                   uint bounce, inout PathState path,
                                                   inout RayDesc ray) {
    DielectricCall data = {};
    data.incoming = ray.Direction;
    data.normal =
        dot(ray.Direction, hit.endpoint.normal) < 0. ? hit.endpoint.normal : -hit.endpoint.normal;
    data.ratio = hit.ior / path.medium_ior;
    data.random = rng.sample_1d((bounce << 3) | BSDF_COMPONENT);
    if (primary_lane >= 0)
        data.random = (float(primary_lane) + data.random) * 0.5;

#if AB_INLINE & 32
    execute_dielectric(data);
#else
    CallShader(STAGE_DIELECTRIC, data);
#endif

    if (data.transmitted != 0) {
        path.extinction = spectral::unbounded_coefficients(hit.normal_or_extinction);
        path.medium_ior = hit.ior;
    }
    path.throughput = path.throughput * data.weight;
    path.bsdf_pdf = 0.;
    ray.Origin = pt::offset_origin(hit.endpoint, data.outgoing);
    ray.Direction = data.outgoing;
    ray.TMin = 0.;
}
func stage_surface<let primary_lane : int = -1>(MaterialHit hit, sampling::CyclesPure rng,
                                                uint bounce, inout PathState path,
                                                inout RayDesc ray, inout SpectralPacket radiance)
    -> bool {
    let view = -ray.Direction;
    // 不透明 delta 导体无连续 NEE；在创建 BSDF 前即可作同一支持域判定。
    let delta_metal = hit.ior > 0. && hit.metalness == 1. && hit.roughness * hit.roughness < 1e-4;
    LocalCall local = {hit.endpoint, rng, bounce << 3, {}};
    if (!delta_metal) {
#if AB_INLINE & 2
        execute_local(local);
#else
        CallShader(STAGE_LOCAL, local);
#endif
    }
    DirectLightWork sun = {};
    if (!delta_metal && params.air.sun_enabled != 0. &&
        (hit.thin > 0. ||
         dot(hit.normal_or_extinction, params.sun) >= -sqrt(2. * params.air.disk))) {
        sun.wi = lighting::sun_direction(params.sun, rng, bounce << 3);
        if (sun.wi.y > params.air.horizon) {
            sun.density = lighting::sun_pdf();
            sun.light = {pt::offset_origin(hit.endpoint, sun.wi), sun.wi, float3(1.),
                         lighting::FAR_DISTANCE};
        }
    }
    VertexCall vertex = {};
    vertex.surface = {{hit.endpoint, hit.normal_or_extinction, view},
                      hit.color,
                      hit.roughness,
                      hit.ior,
                      hit.metalness,
                      hit.thin};
    vertex.nm = path.wavelengths;
    vertex.posterior = path.pdf_weights;
    vertex.lamp_direction = local.work.wi;
    vertex.lamp_pdf = local.work.density;
    vertex.sun_direction = sun.wi;
    vertex.sun_pdf = sun.density;
    vertex.random = float3(rng.sample_2d((bounce << 3) | BSDF_UV),
                           rng.sample_1d((bounce << 3) | BSDF_COMPONENT));
    vertex.keep_sampling = uint(bounce + 1 < MAX_BOUNCES);
#if AB_INLINE & 24
    // 至少还要容纳一次介质命中和一次 miss。开关同时控制采样与主路径分工，
    // 不能以本次辅助样本是否命中来决定是否扣除主路径的太阳盘。
    pt::AxisSpecularChain disk = {params.sun, params.air.disk};
    let use_chain = SPECULAR_CHAIN != 0 && !delta_metal && params.air.sun_enabled > 0. &&
                    disk.height > 0. && bounce + 2 < MAX_BOUNCES;
    pt::ChainSample chain = {};
    if (use_chain)
        chain =
            sample_chain(disk, hit.endpoint, view, path.medium_ior, hit.thin <= 0., rng, bounce);
    SpectralPacket factor;
    execute_vertex<primary_lane>(vertex, chain, factor);
    if (SPECULAR_CHAIN != 0) {
        if (vertex.continuing != 0)
            path.chain.scatter(use_chain && vertex.next_pdf > 0. &&
                               disk.covers(vertex.outgoing, path.medium_ior));
        if (any(factor > 0.))
            radiance = radiance + trace_solar_chain(disk, hit.endpoint, chain.direction,
                                                    path.throughput * factor, path, rng, bounce);
    }
#else
    CallShader(hit.ior == 0. ? STAGE_LAMBERT : STAGE_OPAQUE, vertex);
#endif
    // 贡献按旧吞吐折叠；路径可以提前更新，但可见性及光源谱消费只保留紧凑结果。
    SpectralShadow lamp = {
        local.work.light.origin, local.work.light.direction,
        path.throughput * vertex.lamp *
            spectral::transmittance(path.extinction, path.wavelengths,
                                    local.work.light.limit * length(local.work.light.direction)),
        local.work.light.limit};
    SpectralShadow solar = {
        sun.light.origin, sun.light.direction,
        path.throughput * vertex.sun *
            spectral::transmittance(path.extinction, path.wavelengths, lighting::FAR_DISTANCE),
        sun.light.limit};
    let lamp_rgb = local.work.light.contribution;
    let continuing = vertex.continuing != 0;
    if (continuing) {
        path.throughput = path.throughput * vertex.scatter_factor;
        path.pdf_weights = vertex.posterior;
        path.bsdf_pdf = vertex.next_pdf;
        path.previous_point = hit.endpoint.position;
        ray.Origin = pt::offset_origin(hit.endpoint, vertex.outgoing);
        ray.Direction = vertex.outgoing;
        ray.TMin = 0.;
    }
    // 光源谱只在可见且有非零贡献时展开；不让展开 BSDF 或其提案跨光追调用。
    radiance = radiance + visible_emitter(lamp, path.wavelength_sample, lamp_rgb);
    radiance = radiance + visible_light(solar, path.wavelength_sample, true);
    return continuing;
}
