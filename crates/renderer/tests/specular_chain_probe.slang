import pt;
[[vk::binding(1, 0)]] [[vk::image_format("rgba32f")]] RWTexture2D<float4> film;

// 对所有象限、三条折射轴和两种半球策略检查真实 GPU 上的密度。
[shader("raygeneration")] func raygen_main() {
    let pixel = DispatchRaysIndex().xy;
    let axis = pixel.y % 3;
    let fold = pixel.y >= 3;
    let u = float2((pixel.x + 0.5) / 8., (axis + 0.5) / 3.);
    let s = normalize(float3(2., 3., 4.));
    let n = float3(0., 1., 0.);
    pt::AxisSpecularChain light = {s, 1e-5};
    let air = light.sample(s, u, 1., n, fold);
    let glass = light.sample(s, u, 1.5, n, fold);
    let q = (fold ? 2. : 1.) / (8. * 6.283185307179586 * light.height);
    let expected = q * (1.5 * sqrt(s[axis] * s[axis] + 1.25) / (3. * s[axis]));
    // 折射后光学方向的切向分量不变，法向分量平方恰好多 1.25。
    var square = s * s;
    square[axis] += 1.25;
    let geometry = length(2.25 * glass.direction * glass.direction - square);
    let valid = (!fold || (air.direction.y > 0. && glass.direction.y > 0.)) &&
                light.covers(air.direction, 1.) && light.covers(glass.direction, 1.5) &&
                !light.covers(n, 1.) && !light.covers(n, 1.5);
    pt::ChainCoverage path = {};
    path.dielectric();
    bool ok = !path.replaces_disk();
    path.scatter(true);
    ok = ok && !path.replaces_disk();
    path.dielectric();
    path.dielectric();
    ok = ok && path.replaces_disk();
    path.scatter(false);
    path.dielectric();
    film[pixel] = float4(abs(air.pdf / q - 1.), abs(glass.pdf / expected - 1.), geometry,
                         float(!valid || !ok || path.replaces_disk()));
}
