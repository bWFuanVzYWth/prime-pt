// 静态回放使用生产 PT 的材质解码、纹素发光分布和环境频谱。
#define raygen_main unused_pt_raygen
#include "path_trace.slang"
#undef raygen_main
import vcm;
#include "offline_photon.inc.slang"

// 与离屏 VcmDiagnostics 对应。诊断仅在估计器输出端筛选路径，不改变发射、缓存与 MIS。
static const uint VCM_COUNTS = 1u;
static const uint VCM_CAUSTICS = 2u;
static const uint CAUSTIC_SLOT = 1u << 9u;

func vcm_square(float x) -> float {
    return x * x;
}

func vcm_full_eta(float radius) -> float {
    return math::PI * radius * radius * float(params.iteration.cache.x);
}

func vcm_area(float3 normal, float3 incoming, float full_eta) -> float {
    return full_eta * clamp(abs(dot(normal, incoming)), 0.5, 1.);
}

func vcm_reflective_eta2(ShadingPoint p, float3 incoming, float full_eta) -> float {
    let n = p.endpoint.normal;
    return dot(n, p.view) * dot(n, incoming) > 0. ? vcm_square(vcm_area(n, incoming, full_eta))
                                                  : 0.;
}

func vcm_advance(vcm::Prefix prefix, MaterialHit from, MaterialHit to, PhotonScatter step,
                 float eta2) -> vcm::Prefix {
    let edge = to.endpoint.position - from.endpoint.position;
    return prefix.advance(step.pdf, step.reverse, abs(dot(from.endpoint.normal, step.direction)),
                          abs(dot(to.endpoint.normal, step.direction)), dot(edge, edge), step.delta,
                          eta2);
}

func vcm_material(uint slot) -> uint {
    return vcm::vcm_address(params.iteration.cache.z) + vcm::VCM_CONNECTION_BYTES * slot;
}

#if PHOTON_PROBE
// 独立于相机成像和发射序列。在真实材质上随机游走，穿过镜面链后仍可留下探测点。
[shader("raygeneration")] func raygen_main() {
    let pixel = DispatchRaysIndex().xy;
    let index = pixel.y * DispatchRaysDimensions().x + pixel.x;
    if (index >= params.probe_count)
        return;
    let frame = params.iteration.frame;
    let rng = offline_pt::PathSampler(pixel, frame.xz, frame.w ^ 0x574fe31bu, 64u);
    let ndc = rng.sample_2d(0u, 0u) * 2. - 1.;
    let camera = params.camera;
    var ray =
        RayDesc(camera.origin.xyz, 0.0001,
                normalize(camera.forward.xyz + ndc.x * camera.right.xyz - ndc.y * camera.up.xyz),
                lighting::FAR_DISTANCE);
    let wave = photon_wave();
    var medium = photon_medium(camera.origin.w > 0. ? dielectric::water() : dielectric::AIR, wave);
    let roulette_scale = rcp(medium.ior * medium.ior);
    float beta = 1., unused = 0.;
    var probe = vcm::Probe();
    [loop] for (uint depth = 1u; depth <= frame.y && beta > 0.; ++depth) {
        let hit = photon_trace(ray, wave, medium, 0., beta, unused, false);
        if (hit.status == PathStatus.Miss || !(beta > 0.))
            break;
        let view = -ray.Direction;
        PreparedSurface prepared = {};
        if (hit.status == PathStatus.Scatter)
            prepared = prepare_surface(hit, view, wave.nm);
        if (photon_connectible(hit, prepared))
            probe.consider(camera.origin.xyz, hit.endpoint.position, rng.sample_1d(3u, depth));
        let step = photon_scatter<openpbr::TransportMode.Radiance>(
            hit, view, prepared, wave, rng, depth, beta, roulette_scale, medium);
        beta = step.beta;
        ray = photon_spawn(hit.endpoint, step.direction);
    }
    photons.Store4(probe_base() + index * 16u, asuint(probe.target));
}
#elif PHOTON_EMIT
func vcm_store(uint slot, uint info, MaterialHit hit, float3 view, float beta, vcm::Prefix prefix,
               float eta2, float padding) {
    let p = hit.endpoint;
    let address = vcm::vcm_address(slot);
    photons.Store4(address, asuint(float4(p.position, beta)));
    photons.Store4(address + 16u, asuint(float4(p.normal, p.offset)));
    photons.Store4(address + 32u, uint4(asuint(view), info));
    photons.Store4(address + 48u,
                   asuint(float4(prefix.adjacent, prefix.connections, prefix.merges, eta2)));
    photons.Store4(vcm_material(slot), asuint(float4(hit.normal_or_extinction, hit.ior)));
    let payload = photon_material_base() + 32u * slot;
    photons.Store4(payload, asuint(float4(hit.color, hit.roughness)));
    photons.Store2(payload + 16u, asuint(float2(hit.metalness, hit.thin)));
    let bounds = params.iteration.cache.w + vcm::VCM_BOUNDS_BYTES * slot;
    photons.Store3(bounds, asuint(p.position - padding));
    photons.Store3(bounds + 12u, asuint(p.position + padding));
}

func vcm_light_path(uint path, PhotonWave wave, vcm::RadiusField merge_radius) {
    var slots = vcm::LightSlots(params.iteration, path);
    let pixel = uint2(path & 1023u, path >> 10u);
    let frame = params.iteration.frame.xz;
    let seed = params.iteration.frame.w;
    let rng = offline_pt::PathSampler(pixel, frame, seed ^ 0xe825a4d7u, 64u);
    let launch = photon_launch(pixel, frame, seed, rng, wave, emission_guide(path));
    let emit_sun = launch.sun;
    let lamp = launch.lamp;
    let trace_pdf = launch.trace_pdf;
    let first_pdf = launch.first_pdf;
    var ray = launch.ray;
    var beta = launch.beta;
    if (beta > 0.) {
        let roulette_scale = rcp(beta);
        var medium = PhotonMedium(1., 0.);
        float unused = 0.;
        var hit = photon_trace(ray, wave, medium, 0., beta, unused, false);
        let edge = hit.endpoint.position - lamp.point.position;
        let forward =
            first_pdf * (emit_sun ? abs(dot(hit.endpoint.normal, ray.Direction))
                                  : pt::surface_density_jacobian(edge, hit.endpoint.normal));
        if (hit.status != PathStatus.Miss && forward > 0.) {
            let backward = emit_sun ? 1. : pt::surface_density_jacobian(-edge, lamp.point.normal);
            let connect_pdf =
                emit_sun ? lighting::sun_pdf()
                         : light_tree::light_pmf(hit.endpoint.position, lamp.instance, lamp.quad) *
                               lamp.conditional_area_pdf;
            var prefix = vcm::Prefix.from_emitter(forward, backward, trace_pdf, connect_pdf);
            let limit = params.iteration.frame.y;
            bool delta_chain = true;
            [loop] for (uint depth = 1u; depth <= limit && beta > 0.; ++depth) {
                let view = -ray.Direction;
                PreparedSurface prepared = {};
                float eta2 = 0.;
                if (hit.status == PathStatus.Scatter)
                    prepared = prepare_surface(hit, view, wave.nm);
                if (photon_connectible(hit, prepared)) {
                    let radius = merge_radius.at(hit.endpoint.position);
                    let full_eta = vcm_full_eta(radius);
                    eta2 = vcm_square(vcm_area(hit.endpoint.normal, view, full_eta));
                    // 光源之后至少一次离散散射，且到合并点之前没有连续散射。
                    let info = (depth - 1u) | (uint(emit_sun) << 8u) |
                               (delta_chain && depth > 1u ? CAUSTIC_SLOT : 0u);
                    let slot = slots.reserve(beta, rng.sample_1d(3u, depth), info);
                    if (slot != 0xffffffffu)
                        vcm_store(slot, info, hit, view, beta, prefix, eta2,
                                  merge_radius.bounds_padding(radius));
                }
                if (depth == limit)
                    break;
                let step = photon_scatter<openpbr::TransportMode.Importance>(
                    hit, view, prepared, wave, rng, depth, beta, roulette_scale, medium);
                delta_chain = delta_chain && step.delta;
                beta = step.beta;
                if (!(beta > 0.))
                    break;
                ray = photon_spawn(hit.endpoint, step.direction);
                let next = photon_trace(ray, wave, medium, 0., beta, unused, false);
                if (next.status == PathStatus.Miss)
                    break;
                let merge_eta2 = eta2 > 0. && dot(hit.endpoint.normal, view) *
                                                      dot(hit.endpoint.normal, step.direction) >
                                                  0.
                                     ? eta2
                                     : 0.;
                prefix = vcm_advance(prefix, hit, next, step, merge_eta2);
                hit = next;
            }
        }
    }
    slots.finish(photons, params.iteration);
}

[shader("raygeneration")] func raygen_main() {
    let pixel = DispatchRaysIndex().xy;
    let size = DispatchRaysDimensions().xy;
    let wave = photon_wave();
    let merge_radius = vcm::RadiusField(params.iteration);
    let light_paths = params.iteration.cache.x;
    [loop] for (uint path = pixel.y * size.x + pixel.x; path < light_paths; path += size.x * size.y)
        vcm_light_path(path, wave, merge_radius);
}
#else

func vcm_attenuation(PhotonMedium medium, float r2) -> float {
    return exp(-medium.extinction * sqrt(r2));
}

func vcm_direct(PreparedSurface eye, vcm::Prefix prefix, PhotonLamp lamp, PhotonMedium medium,
                float full_eta, float sun_fraction, EmissionGuide guide) -> float {
    if (!(lamp.density > 0. && lamp.radiance > 0.))
        return 0.;
    let p = eye.point.endpoint;
    let edge = lamp.point.position - p.position;
    let r2 = dot(edge, edge);
    if (!(r2 > 0.))
        return 0.;
    let direction = edge * rsqrt(r2);
    let cosine = dot(lamp.point.normal, -direction);
    let base_pdf = photon_emission_pdf(cosine, lamp.sided);
    if (!(base_pdf > 0.))
        return 0.;
    let emission_pdf =
        vcm::EmissionCone(lamp.point.position, guide.target).pdf(-direction, base_pdf);
    if (!(emission_pdf > 0.))
        return 0.;
    let f = photon_evaluate(eye, direction, false);
    if (!(f.response > 0.) || !photon_visible(p, lamp.point))
        return 0.;
    let geometry = abs(cosine) / r2;
    let eta2 = vcm_reflective_eta2(eye.point, direction, full_eta);
    let trace_pdf = (1. - sun_fraction) *
                    light_tree::light_pmf(guide.target.xyz, lamp.instance, lamp.quad) *
                    lamp.conditional_area_pdf;
    let competitors =
        vcm_square(geometry * f.pdf / lamp.density) +
        vcm_square(trace_pdf / lamp.density * emission_pdf * abs(dot(p.normal, direction)) / r2) *
            prefix.connection_sum(eta2, f.reverse);
    return vcm_attenuation(medium, r2) * f.response * lamp.radiance * geometry /
           (lamp.density * (1. + competitors));
}

func vcm_sun(PreparedSurface eye, sampling::CyclesPure rng, PhotonMedium medium, PhotonWave wave,
             uint depth, vcm::Prefix prefix, float full_eta, float sun_fraction,
             EmissionGuide guide) -> float {
    if (!(sun_fraction > 0.) || medium.extinction > 0.)
        return 0.;
    let direction = lighting::sun_direction(params.sun, rng, depth << 3u);
    if (!photon_in_sun(direction))
        return 0.;
    let f = photon_evaluate(eye, direction, false);
    if (!(f.response > 0.))
        return 0.;
    let ray = photon_spawn(eye.point.endpoint, direction);
    let light = SpectralShadow(ray.Origin, ray.Direction, SpectralPacket(1.), ray.TMax);
    let incoming = visible_light(light, wave.key, true);
    let pdf = lighting::sun_pdf();
    let first_area = photon_sun_first_pdf(eye.point.endpoint, direction, guide);
    let eta2 = vcm_reflective_eta2(eye.point, direction, full_eta);
    let competitors = vcm_square(f.pdf / pdf) + vcm_square(sun_fraction * first_area) *
                                                    prefix.connection_sum(eta2, f.reverse);
    return f.response * packet_lane(incoming, 0) / (pdf * (1. + competitors));
}

func vcm_connect(PreparedSurface eye, vcm::Prefix prefix, uint slot, uint remaining,
                 PhotonWave wave, PhotonMedium medium, float full_eta) -> float {
    let address = vcm::vcm_address(slot);
    let info = photons.Load4(address + 32u);
    if ((info.w & 255u) >= remaining)
        return 0.;
    let flux = asfloat(photons.Load4(address));
    let n = asfloat(photons.Load4(address + 16u));
    let edge = flux.xyz - eye.point.endpoint.position;
    let r2 = dot(edge, edge);
    if (!(r2 > 0.))
        return 0.;
    let direction = edge * rsqrt(r2);
    let f_eye = photon_evaluate(eye, direction, false);
    if (!(f_eye.response > 0.))
        return 0.;
    let target = pt::TriangleEndpoint(flux.xyz, n.xyz, n.w, float3(0.));
    if (!photon_visible(eye.point.endpoint, target))
        return 0.;
    let address_material = photon_material_base() + 32u * slot;
    let normal_ior = asfloat(photons.Load4(vcm_material(slot)));
    let rgb_roughness = asfloat(photons.Load4(address_material));
    let metal_thin = asfloat(photons.Load2(address_material + 16u));
    MaterialHit hit = {};
    hit.endpoint = pt::SurfacePoint(flux.xyz, n.xyz, n.w);
    hit.normal_or_extinction = normal_ior.xyz;
    hit.ior = normal_ior.w;
    hit.color = rgb_roughness.xyz;
    hit.roughness = rgb_roughness.w;
    hit.metalness = metal_thin.x;
    hit.thin = metal_thin.y;
    let surface = prepare_surface(hit, asfloat(info.xyz), wave.nm);
    let f_light = photon_evaluate(surface, -direction, true);
    if (!(f_light.response > 0.))
        return 0.;
    let terms = asfloat(photons.Load4(address + 48u));
    let light_prefix = vcm::Prefix(terms.x, terms.y, terms.z);
    let from_eye = f_eye.pdf * pt::surface_density_jacobian(edge, n.xyz);
    let from_light = f_light.pdf * pt::surface_density_jacobian(-edge, eye.point.endpoint.normal);
    let eta2 = vcm_reflective_eta2(eye.point, direction, full_eta);
    let light_eta2 = dot(n.xyz, surface.point.view) * dot(n.xyz, -direction) > 0. ? terms.w : 0.;
    let competitors =
        vcm_square(from_eye) * light_prefix.connection_sum(light_eta2, f_light.reverse) +
        vcm_square(from_light) * prefix.connection_sum(eta2, f_eye.reverse);
    return vcm_attenuation(medium, r2) * flux.w * f_eye.response * f_light.response /
           (r2 * (1. + competitors));
}

func vcm_gather(PreparedSurface eye, vcm::Prefix prefix, uint remaining, float radius,
                float full_eta, inout float2 accepted) -> float {
    let p = eye.point;
    let n = dot(p.endpoint.normal, p.view) > 0. ? p.endpoint.normal : -p.endpoint.normal;
    let radius2 = radius * radius;
    let ray = RayDesc(p.endpoint.position, 0., float3(1., 0., 0.), max(radius * 1e-6, 1e-16));
    RayQuery<RAY_FLAG_FORCE_NON_OPAQUE> query;
    query.TraceRayInline(photon_bounds, 0u, 0xffu, ray);
    float sum = 0.;
    [loop] while (query.Proceed()) {
        let slot = query.CandidatePrimitiveIndex();
        let address = vcm::vcm_address(slot);
        let flux = asfloat(photons.Load4(address));
        let edge = flux.xyz - p.endpoint.position;
        let r2 = dot(edge, edge);
        let height = dot(n, edge);
        if (r2 >= radius2 || height * height > 0.01 * radius2)
            continue;
        let info = photons.Load4(address + 32u);
        if ((params.vcm_diagnostics & VCM_CAUSTICS) != 0u && (info.w & CAUSTIC_SLOT) == 0u)
            continue;
        let incoming = asfloat(info.xyz);
        let cosine = dot(n, incoming);
        if ((info.w & 255u) >= remaining || !(cosine > 0.))
            continue;
        let ellipse = vcm::MergeEllipse(n, incoming, cosine);
        if (ellipse.squared_radius(edge, r2, height) >= radius2)
            continue;
        var photon_normal = asfloat(photons.Load3(address + 16u));
        photon_normal *= dot(photon_normal, incoming) > 0. ? 1. : -1.;
        if (dot(n, photon_normal) <= 0.9)
            continue;
        let f = photon_evaluate(eye, incoming, false);
        if (!(f.response > 0.))
            continue;
        accepted += (info.w & 256u) != 0u ? float2(1., 0.) : float2(0., 1.);
        let eta = full_eta * ellipse.minor_ratio;
        let terms = asfloat(photons.Load3(address + 48u));
        let light_prefix = vcm::Prefix(terms.x, terms.y, terms.z);
        let denominator =
            eta * eta + light_prefix.merging_sum(f.pdf) + prefix.merging_sum(f.reverse);
        sum += flux.w * (f.response / abs(dot(p.normal, incoming))) * (eta / denominator);
    }
    return sum;
}

func vcm_camera(PhotonWave wave, vcm::RadiusField merge_radius, out float2 accepted) -> float {
    accepted = 0.;
    let pixel = DispatchRaysIndex().xy;
    let frame = params.iteration.frame.xz;
    let seed = params.iteration.frame.w;
    let rng = offline_pt::PathSampler(pixel, frame, seed, params.sample_group);
    let connections =
        offline_pt::PathSampler(pixel, frame, seed ^ 0xa511e9b3u, params.sample_group);
    let lamps = offline_pt::PathSampler(pixel, frame, seed ^ 0x9b6c1eb5u, params.sample_group);
    let solar =
        sampling::CyclesPure(pixel, frame.x, seed ^ frame.y ^ 0x761b13a1u, params.sample_group);
    var ray = camera_ray(params.camera, rng.sample_2d(0u, 0u));
    var medium =
        photon_medium(params.camera.origin.w > 0. ? dielectric::water() : dielectric::AIR, wave);
    let roulette_scale = rcp(medium.ior * medium.ior);
    let sun_fraction = photon_sun_fraction();
    let count = params.iteration.cache.x;
    let path = min(uint(connections.sample_1d(0u, 0u) * float(count)), count - 1u);
    let guide = emission_guide(path);
    let first_slot = path * params.iteration.cache.y;
    let info = photons.Load(vcm::vcm_address(first_slot) + 44u);
    let light_count = info == 0xffffffffu ? 0u : info >> 16u;
    let caustics = (params.vcm_diagnostics & VCM_CAUSTICS) != 0u;
    float beta = 1., radiance = 0.;
    var hit = photon_trace(ray, wave, medium, 1., beta, radiance, !caustics);
    var previous = ray.Origin;
    vcm::Prefix prefix = {};
    let limit = params.iteration.frame.y;
    [loop] for (uint depth = 1u; hit.status != PathStatus.Miss && beta > 0.; ++depth) {
        let view = -ray.Direction;
        if (!caustics && hit.intensity > 0.) {
            float competitors = 0.;
            if (hit.area > 0. && prefix.adjacent > 0.) {
                let p = light_tree::light_pmf(previous, hit.instance, hit.quad) / hit.area;
                competitors += vcm_square(p) * prefix.adjacent;
            }
            if (hit.area > 0. && prefix.connection_ratio() > 0.) {
                let p = (1. - sun_fraction) *
                        light_tree::light_pmf(guide.target.xyz, hit.instance, hit.quad) / hit.area;
                let directional = vcm::EmissionCone(hit.endpoint.position, guide.target)
                                      .pdf(view, photon_emission_pdf(dot(hit.endpoint.normal, view),
                                                                     hit.emission_mis == 2u));
                competitors += vcm_square(p * directional) * prefix.connection_ratio();
            }
            radiance += beta *
                        packet_lane(spectral::emission(hit.color * hit.intensity, wave.nm), 0) /
                        (1. + competitors);
        }
        if (depth > limit)
            break;
        PreparedSurface prepared = {};
        if (hit.status == PathStatus.Scatter)
            prepared = prepare_surface(hit, view, wave.nm);
        let connectible = photon_connectible(hit, prepared);
        let radius = connectible ? merge_radius.at(hit.endpoint.position) : 0.;
        let full_eta = vcm_full_eta(radius);
        if (connectible) {
            let remaining = limit + 1u - depth;
            if (!caustics) {
                let lamp = photon_sample_lamp(hit.endpoint.position, lamps, depth, wave);
                radiance += beta * vcm_direct(prepared, prefix, lamp, medium, full_eta,
                                              sun_fraction, guide);
                radiance += beta * vcm_sun(prepared, solar, medium, wave, depth, prefix, full_eta,
                                           sun_fraction, guide);
            }
            radiance += beta * vcm_gather(prepared, prefix, remaining, radius, full_eta, accepted);
            if (!caustics && light_count > 0u && remaining > 1u) {
                let u = connections.sample_1d(1u, depth);
                let slot = first_slot + min(uint(u * float(light_count)), light_count - 1u);
                radiance +=
                    beta * float(light_count) *
                    vcm_connect(prepared, prefix, slot, remaining - 1u, wave, medium, full_eta);
            }
        }
        let step = photon_scatter<openpbr::TransportMode.Radiance>(
            hit, view, prepared, wave, rng, depth, beta, roulette_scale, medium);
        beta = step.beta;
        if (!(beta > 0.))
            break;
        let eta2 = connectible && !step.delta
                       ? vcm_reflective_eta2(prepared.point, step.direction, full_eta)
                       : 0.;
        float sun_weight = 1.;
        if (!caustics && sun_fraction > 0. && (step.delta || connectible) &&
            medium.extinction == 0. && photon_in_sun(step.direction)) {
            if (step.delta) {
                // 镜面末跳不能直接采光或合并，但更早的 VC/VM 仍能生成同一路径。
                // 与 Prefix.advance 的离散分支一致，太阳投影已经包含出射余弦。
                let prior = prefix.connection_ratio();
                if (prior > 0. && step.reverse > 0.) {
                    let area = photon_sun_first_pdf(hit.endpoint, step.direction, guide);
                    let ratio =
                        sun_fraction * lighting::sun_pdf() * area * (step.reverse / step.pdf);
                    sun_weight = rcp(1. + vcm_square(ratio) * prior);
                }
            } else {
                let ratio = lighting::sun_pdf() / step.pdf;
                let first_area = photon_sun_first_pdf(hit.endpoint, step.direction, guide);
                sun_weight = rcp(1. + vcm_square(ratio) +
                                 vcm_square(sun_fraction * ratio * first_area) *
                                     prefix.connection_sum(eta2, step.reverse));
            }
        }
        previous = hit.endpoint.position;
        ray = photon_spawn(hit.endpoint, step.direction);
        let next = photon_trace(ray, wave, medium, sun_weight, beta, radiance, !caustics);
        if (next.status == PathStatus.Miss)
            break;
        prefix = vcm_advance(prefix, hit, next, step, eta2);
        hit = next;
    }
    return radiance;
}

[shader("raygeneration")] func raygen_main() {
    let wave = photon_wave();
    float2 accepted;
    let value = vcm_camera(wave, vcm::RadiusField(params.iteration), accepted);
    SpectralPacket packet = SpectralPacket(0.);
    packet_set(packet, 0, value);
    let rgb = spectral::sampled_to_linear_bt709(packet, wave.nm, wave.key.u, wave.key.hero);
    let pixel = DispatchRaysIndex().xy;
    let target = uint2(pixel.x, DispatchRaysDimensions().y - 1u - pixel.y);
    // 诊断图统计通过几何与 BSDF 检查的太阳/面光源合并次数，以及至少命中一次的路径占比。
    let result = (params.vcm_diagnostics & VCM_COUNTS) != 0u
                     ? float3(accepted, float(any(accepted > 0.)))
                     : rgb;
    offline_pt::accumulate(film, target, params.iteration.frame.xz, result);
}
#endif
