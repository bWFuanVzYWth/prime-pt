#include "camera.slang"
struct Params {
    Camera camera;
    float4 faceLight[2];
};
#define FILM_FORMAT "rgba8"
#include "surface.slang"
#include "trace_first_hit.slang"

static const uint MAX_LAYERS = 16;
static const float MIN_TRANSMITTANCE = 1. / 255.;

[shader("anyhit")] func any_hit_main(inout hit : Hit,
                                     attr : BuiltInTriangleIntersectionAttributes) {
    if (!covered(attr, CUTOUT | TRANSLUCENT))
        IgnoreHit();
}

    [shader("raygeneration")] func raygen_main() {
    RayDesc ray = camera_ray(params.camera);
    float3 color = 0;
    float remaining = 1;
    for (uint layer = 0; layer < MAX_LAYERS; ++layer) {
        let hit = trace_camera(ray);
        if (hit.primitive == MISS)
            break;
        let face = load_face(hit.instance, hit.primitive);
        let texel = surface(face, hit.instance, hit.primitive, hit.bary);
        let opacity = (face.flags & TRANSLUCENT) != 0 ? texel.a : 1;
        let direction = face.flags >> 29;
        let light = params.faceLight[direction >> 2][direction & 3];
        color += remaining * opacity * texel.rgb * light;
        remaining *= 1 - opacity;
        if (remaining <= MIN_TRANSMITTANCE)
            break;
        ray.TMin = asfloat(asuint(hit.t) + 1);
    }
    let pixel = DispatchRaysIndex().xy;
    film[uint2(pixel.x, DispatchRaysDimensions().y - 1 - pixel.y)] = float4(color, 1);
}
