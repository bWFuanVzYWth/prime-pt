// 生产默认全部内联；显式 callable 编译或消融掩码保留分阶段对照能力。
#ifndef AB_INLINE
#if defined(CALLABLE_KIND)
#define AB_INLINE 0
#else
#define AB_INLINE 127
#endif
#endif
#ifndef AB_STUB
#define AB_STUB 0
#endif
#if (defined(CALLABLE_KIND) && CALLABLE_KIND == 0) || (AB_INLINE & 1)
func execute_finish(inout FinishCall data) {
#if AB_STUB & 1
    data.rgb = float3(0.1);
    return;
#endif
    data.rgb = spectral::sampled_to_linear_bt709(apply_view_fog(data.radiance), data.nm,
                                                 data.sample_u, data.hero);
}

#if (defined(CALLABLE_KIND) && CALLABLE_KIND == 0)
[shader("callable")] func finish_main(inout FinishCall data) { execute_finish(data); }
#endif
#endif
#if (defined(CALLABLE_KIND) && CALLABLE_KIND == 1) || (AB_INLINE & 2)
func execute_local(inout LocalCall data) {
    data.work = {};
    data.work.density =
        lighting::sample_local(data.point, data.rng, data.domain, data.work.light, data.work.wi);
}

#if (defined(CALLABLE_KIND) && CALLABLE_KIND == 1)
[shader("callable")] func local_light_main(inout LocalCall data) { execute_local(data); }
#endif
#endif
#if (defined(CALLABLE_KIND) && CALLABLE_KIND == 2) || (AB_INLINE & 4)
func execute_mis(inout EmissionMisCall data) {
    data.weight = lighting::emission_weight(data.point, data.area, data.quad, data.instance,
                                            data.previous, data.pdf);
}

#if (defined(CALLABLE_KIND) && CALLABLE_KIND == 2)
[shader("callable")] func emission_mis_main(inout EmissionMisCall data) { execute_mis(data); }
#endif
#endif
#if (defined(CALLABLE_KIND) && (CALLABLE_KIND == 3 || CALLABLE_KIND == 4)) || (AB_INLINE & 24)
func execute_vertex<let primary_lane : int = -1>(inout VertexCall data, pt::ChainSample chain,
                                                 out SpectralPacket chain_factor) {
    chain_factor = SpectralPacket(0.);
    let input = data.surface;
    MaterialHit hit = {};
    hit.endpoint = input.point.endpoint;
    hit.normal_or_extinction = input.point.normal;
    hit.color = input.color;
    hit.roughness = input.roughness;
#if defined(CALLABLE_KIND) && CALLABLE_KIND == 4
    hit.ior = 0.;
#else
    hit.ior = input.ior;
#endif
    hit.metalness = input.metalness;
    hit.thin = input.thin;
    let prepared = prepare_surface(hit, input.point.view, data.nm);
    let bsdf = prepared.bsdf;
    let frame = openpbr::kernel::frame_from_normal(input.point.normal);
    let wi = openpbr::kernel::to_local(frame, input.point.view);
    openpbr::hwss::DirectionSample proposal = {};
    if (data.keep_sampling != 0)
        proposal = openpbr::hwss::sample_direction<primary_lane>(wi, data.random, bsdf);
    let geometric = dot(input.point.endpoint.normal, input.point.view) < 0.
                        ? -input.point.endpoint.normal
                        : input.point.endpoint.normal;
    data.lamp = data.sun = data.scatter_factor = SpectralPacket(0.);
    data.continuing = 0;
    // 镜面链复用同一份材质和连续求值体。第四个方向独占其路径子集，不用更新后的波长后验。
    [loop] for (uint slot = 0; slot < (chain.pdf > 0. ? 4u : 3u); ++slot) {
        let scatter = slot == 2;
        if (scatter && (!proposal.valid || data.keep_sampling == 0))
            continue;
        let world_direction = slot == 3   ? chain.direction
                              : slot == 0 ? data.lamp_direction
                                          : data.sun_direction;
        let light_pdf = slot == 3 ? chain.pdf : slot == 0 ? data.lamp_pdf : data.sun_pdf;
        if (!scatter &&
            (light_pdf <= 0. ||
             dot(input.point.normal, world_direction) * dot(geometric, world_direction) <= 0. ||
             (bsdf.subsurface <= 0. && dot(geometric, world_direction) <= 0.)))
            continue;
        let wo = scatter ? proposal.direction : openpbr::kernel::to_local(frame, world_direction);
        // 离散质量与 VNDF 导体结果来自方向选择阶段，其余方向只进入这一处连续 evaluate。
        let value = scatter && proposal.evaluated
                        ? proposal.value
                        : openpbr::hwss::evaluate<primary_lane>(wi, wo, bsdf);
        if (slot == 3) {
            if ((openpbr::kernel::to_bsdf_event_flags(value.flags) & openpbr::DISCRETE) == 0)
                chain_factor = value.response / light_pdf;
            continue;
        }
        if (!scatter) {
            let density = dot(data.posterior, value.pdf);
            let response =
                value.response *
                ((data.keep_sampling != 0 ? lighting::mis_weight(light_pdf, density) : 1.) /
                 light_pdf);
            if (slot == 0)
                data.lamp = response;
            else
                data.sun = response;
            continue;
        }
        let events = openpbr::kernel::to_bsdf_event_flags(value.flags);
        let outgoing = (events & openpbr::DISCRETE) != 0
                           ? normalize(reflect(-input.point.view, input.point.normal))
                           : openpbr::kernel::to_world(frame, wo);
        if (events == 0 || !all(isfinite(value.response)) || any(value.response < 0.) ||
            !all(isfinite(value.pdf)) || !all(isfinite(outgoing)) ||
            !openpbr::kernel::geometric_event_support(geometric, input.point.view, outgoing,
                                                      events))
            continue;
        let density = spectral::advance_density(data.posterior, value.pdf);
        if (!(density > 0.))
            continue;
        data.scatter_factor = value.response / density;
        data.next_pdf = (events & openpbr::DISCRETE) == 0 ? density : 0.;
        data.outgoing = outgoing;
        data.continuing = 1;
    }
}

#if (defined(CALLABLE_KIND) && (CALLABLE_KIND == 3 || CALLABLE_KIND == 4))
#if CALLABLE_KIND == 3
#define VERTEX_ENTRY opaque_main
#else
#define VERTEX_ENTRY lambert_main
#endif
[shader("callable")] func VERTEX_ENTRY(inout VertexCall data) {
    pt::ChainSample chain = {};
    SpectralPacket unused;
    execute_vertex(data, chain, unused);
}
#endif
#endif
#if (defined(CALLABLE_KIND) && CALLABLE_KIND == 5) || (AB_INLINE & 32)
func execute_dielectric(inout DielectricCall data) {
    float3 weight;
    data.transmitted = uint(dielectric::scatter(data.incoming, data.normal, data.ratio, data.random,
                                                data.outgoing, weight));
    data.weight = weight.x;
}

#if (defined(CALLABLE_KIND) && CALLABLE_KIND == 5)
[shader("callable")] func dielectric_main(inout DielectricCall data) { execute_dielectric(data); }
#endif
#endif
#if (defined(CALLABLE_KIND) && CALLABLE_KIND == 6) || (AB_INLINE & 64)
func execute_source(inout SourceCall data) {
#if AB_STUB & 64
    if (data.kind != 2) {
        data.value = SpectralPacket(1.);
        return;
    }
#endif
    data.value = data.kind == 2 ? spectral::coefficient(data.rgb, data.nm)
                                : spectral::emission(data.rgb, data.nm);
}

#if (defined(CALLABLE_KIND) && CALLABLE_KIND == 6)
[shader("callable")] func source_main(inout SourceCall data) { execute_source(data); }
#endif
#endif
