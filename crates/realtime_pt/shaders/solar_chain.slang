// 只在连续散射点另外估计「至少一个光滑介质事件后命中太阳盘」。
// 方向提案、雅可比及互斥分工见引擎 pt::AxisSpecularChain / ChainCoverage。
// 为每个起点预留独立的绝对反弹维度，辅助路径长短不扰动主路径和首面双采样。
uint chain_domain(uint bounce) {
    return 0x80000000u | (bounce << 10);
}

pt::ChainSample sample_chain(pt::AxisSpecularChain light, pt::SurfacePoint point, float3 view,
                             float ior, bool fold, sampling::CyclesPure rng, uint bounce) {
    let domain = chain_domain(bounce);
    let disk = lighting::sun_direction(params.sun, rng, domain);
    let normal = dot(point.normal, view) < 0. ? -point.normal : point.normal;
    return light.sample(disk, rng.sample_2d(domain | 1u), ior, normal, fold);
}

// 逆推只提出起始方向。真实几何决定拓扑，包含水、全反射、裁切纹素与染色吸收。
// 只消费终点太阳盘，因此无需计算中间发光或沿途天空，也不需要保存顶点数组。
SpectralPacket trace_solar_chain(pt::AxisSpecularChain light, pt::SurfacePoint point,
                                 float3 direction, SpectralPacket beta, PathState path,
                                 sampling::CyclesPure rng, uint bounce) {
    var ray = RayDesc(pt::offset_origin(point, direction), 0., direction, lighting::FAR_DISTANCE);
    var ior = path.medium_ior;
    var extinction = path.extinction;
    [loop] for (uint d = bounce + 1; d < MAX_BOUNCES; ++d) {
        MaterialHit hit = {};
        for (uint overlay = 0; overlay < 32; ++overlay) {
            hit.status = PathStatus.LightPath;
            hit.emission_mis = 0;
            // 后继只有介质散射或终止，省去逐段 SER，主路径仍按管线设置重排。
            TraceRay(scene, SURFACE_RAY_FLAGS, 0xff, 0, 1, 0, ray, hit);
            if (hit.status != PathStatus.Overlay)
                break;
            ray.TMin = asfloat(asuint(hit.distance) + 1);
        }
        if (hit.status == PathStatus.Miss && d > bounce + 1 &&
            ray.Direction.y > params.air.horizon && light.hits_light(ray.Direction))
            return beta * spectral::transmittance(extinction, path.wavelengths, hit.distance) *
                   params.air.sun_spectrum(path.wavelengths);
        if (hit.status != PathStatus.Dielectric)
            break;
        beta = beta * spectral::transmittance(extinction, path.wavelengths, hit.distance);
        let n = dot(ray.Direction, hit.endpoint.normal) < 0. ? hit.endpoint.normal
                                                             : -hit.endpoint.normal;
        // n 朝向入射侧。若太阳也在这侧，折射将保留错误的法向符号，轴对齐
        // 链迟早需要在同轴反射。此时用 sqrt(F) 多抽反射，另一侧仍用 F，
        // 避免长直穿链连乘透射补偿。只改变提案，两个分支都按实际概率加权。
        let favor_reflection = dot(n, light.center) > 0.;
        let u = rng.sample_1d(chain_domain(bounce) | (d << 3) | BSDF_COMPONENT);
        float3 next, weight;
        if (dielectric::scatter(ray.Direction, n, hit.ior / ior, u, next, weight,
                                favor_reflection)) {
            ior = hit.ior;
            extinction = spectral::unbounded_coefficients(hit.normal_or_extinction);
        }
        beta = beta * weight.x;
        if (!any(beta > 0.))
            break;
        ray = RayDesc(pt::offset_origin(hit.endpoint, next), 0., next, lighting::FAR_DISTANCE);
    }
    return SpectralPacket(0.);
}
