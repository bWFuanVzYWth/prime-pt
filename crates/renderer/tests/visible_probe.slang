import hwss;
import visible_wavelengths;
[[vk::binding(1, 0)]] [[vk::image_format("rgba32f")]] RWTexture2D<float4> film;
struct Args {
    uint4 control;
    float4 solar;
};
[[vk::binding(5, 0)]] ConstantBuffer<Args> args;
[shader("raygeneration")] void raygen_main() {
    let pixel = DispatchRaysIndex().xy;
    let size = DispatchRaysDimensions().xy;
    let index = pixel.y * size.x + pixel.x;
    let nm =
        spectral::wavelengths((float(index) + asfloat(args.control.y)) / float(size.x * size.y));
    if (args.control.x == 0)
        film[pixel] = nm;
    else if (args.control.x == 1)
        film[pixel] = color::spectrum::visible_wavelengths_pdf(nm);
    else {
        let power = args.control.x == 2   ? float4(1.)
                    : args.control.x == 3 ? spectral::emission(float3(1.), nm)
                                          : spectral::native_spectrum(args.solar, nm);
        film[pixel] = float4(spectral::to_linear_bt709(0.25 * power, nm, args.control.x == 4), 1.);
    }
} struct Hit {
    float unused;
};
[shader("miss")] void miss_main(inout Hit hit) {
}[shader("closesthit")] void closest_hit_main(inout Hit hit,
                                              BuiltInTriangleIntersectionAttributes attr) {
}
