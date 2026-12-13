#define PRIMARY_SPLIT 1
#define raygen_main production_raygen_main
#include "path_trace.slang"
#undef raygen_main

// 正入射玻璃、水、玻璃接缝、等 IOR 和全反射。分别核对方向、介质交接及两路的物理权重。
func interface_error(uint2 pixel, uint lane) -> float {
    let gap = pixel.y == 2;
    let tir = pixel.y == 4;
    let initial = gap || tir ? 1.5 : 1.;
    MaterialHit hit = {};
    hit.endpoint.normal = float3(0., 0., 1.);
    hit.thin = float(gap);
    hit.ior = pixel.y == 1 ? 1.333 : (tir || pixel.y == 3 ? 1. : 1.5);
    PathState path = {};
    path.medium_ior = initial;
    path.throughput = SpectralPacket(1.);
    RayDesc ray = {};
    ray.Direction = tir ? float3(0.8, 0., -0.6) : -hit.endpoint.normal;
    stage_dielectric(true, hit, sampling::CyclesPure(pixel, 0u, 0u, 64u), 0u, path, ray);
    let eta = hit.ior / initial;
    let k = (eta - 1.) / (eta + 1.);
    let F = gap ? 2. * 0.04 / 1.04 : tir ? 1. : k * k;
    let reflected = tir || (F > 0. && lane == 0);
    let mass = F == 1. || F == 0. ? 1. : 0.5;
    let expected = reflected ? F : (1. - F) / (eta * eta);
    if ((ray.Direction.z > 0.) != reflected || path.medium_ior != (reflected ? initial : hit.ior))
        return 1.;
    return abs(mass * packet_lane(path.throughput, 0) - expected);
}

// 让选择维度扫过两个半区，粗糙高光与底层仍须各走一次。用纯金属和纯漫反射的
// 同一方向提案作对照，核对两种分支使用的完整混合密度。
func layer_error(uint2 pixel, uint lane) -> float {
    let wi = float3(0., 0., 1.);
    let u = float3(0.32, 0.61, (float(pixel.x) + 0.5) / 8.);
    openpbr::hwss::State layer = {};
    layer.color = layer.subsurface_color = SpectralPacket(0.6);
    layer.ior = 1.5;
    layer.alpha = pixel.y % 2 == 0 ? 0.0004 : 0.12;
    layer.dielectric_energy = float2(1., 0.04);
    layer.subsurface = pixel.y >= 4 ? 1. : 0.;
    layer.metalness = pixel.y == 2 || pixel.y == 3 ? 0.4 : 0.;
    var metal = layer;
    metal.metalness = 1.;
    var base = layer;
    base.metalness = 0.;
    base.dielectric_energy = 0.;
    let reflection = openpbr::hwss::DirectionProposal.PrimaryReflection;
    let interior = openpbr::hwss::DirectionProposal.PrimaryInterior;
    let sample = openpbr::hwss::sample_direction(wi, u, layer, lane == 1 ? interior : reflection);
    let spec = openpbr::hwss::sample_direction(wi, u, metal, interior);
    let diffuse = openpbr::hwss::sample_direction(wi, u, base, reflection);
    if (!sample.valid || !spec.valid || !diffuse.valid ||
        length(spec.direction - diffuse.direction) < 1e-3)
        return 1.;
    let wo = sample.direction;
    let pdf = openpbr::hwss::evaluate(wi, wo, layer, true).pdf;
    let a = openpbr::hwss::evaluate(wi, wo, metal, true).pdf;
    let b = openpbr::hwss::evaluate(wi, wo, base, true).pdf;
    let expected = 0.5 * packet_lane(a + b, 0);
    if (!(expected > 0.))
        return 1.;
    return length(wo - (lane == 0 ? spec.direction : diffuse.direction)) +
           abs(packet_lane(pdf, 0) / expected - 1.);
}

[shader("raygeneration")] void raygen_main() {
    let pixel = DispatchRaysIndex().xy;
    let lane = PRIMARY_SPLIT_LANE;
    let errors = float2(interface_error(pixel, lane), layer_error(pixel, lane));
    // 第一路留下哨兵，缺少第二路或通道编号未特化时不能通过检查。
    let index = pixel.y * DispatchRaysDimensions().x + pixel.x;
    if (lane == 0) {
        primary_radiance[index] = float4(errors, 1., 1.);
        film[pixel] = float4(1.);
    } else {
        let first = primary_radiance[index];
        film[pixel] = float4(first.xy, errors + abs(first.zw - 1.));
    }
}
