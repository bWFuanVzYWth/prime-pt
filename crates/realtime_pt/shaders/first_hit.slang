#include "camera.slang"
struct Params {
    Camera camera;
};
#define FILM_FORMAT "rgba32f"
#include "surface.slang"
#include "trace_first_hit.slang"

[shader("anyhit")] func any_hit_main(inout hit : Hit,
                                     attr : BuiltInTriangleIntersectionAttributes) {
    if (!covered(attr, CUTOUT))
        IgnoreHit();
}

    [shader("raygeneration")] func raygen_main() {
    RayDesc ray = camera_ray(params.camera);
    let hit = trace_camera(ray);
    float4 color = 0;
    if (hit.primitive != MISS) {
        let face = load_face(hit.instance, hit.primitive);
        let texel = surface(face, hit.instance, hit.primitive, hit.bary);
        color = float4(texel.rgb, hit.t);
    }
    film[DispatchRaysIndex().xy] = color;
}
