module first_hit;
import camera;
import surface;

struct Params {
    Camera camera;
};
[[vk::binding(1, 0)]] [[vk::image_format("rgba32f")]]
RWTexture2D<float4> film;
[[vk::binding(5, 0)]]
ConstantBuffer<Params> params;

static const uint POSITION_WORDS = 12;

struct Hit {
    float4 texel;
    float t;
};

[shader("miss")] func miss_main(inout hit : Hit) { hit.t = -1.; }

    [shader("closesthit")] func
    closest_hit_main(inout hit : Hit, attr : BuiltInTriangleIntersectionAttributes) {
    let instance = InstanceID();
    let primitive = PrimitiveIndex();
    let face = load_face(instance, primitive);
    hit.texel = Surface<false, POSITION_WORDS>.decode(face, instance, primitive, attr.barycentrics);
    hit.t = RayTCurrent();
}

[shader("anyhit")] func any_hit_main(inout hit : Hit,
                                     attr : BuiltInTriangleIntersectionAttributes) {
    if (!covered<POSITION_WORDS>(attr, CUTOUT))
        IgnoreHit();
}

    [shader("raygeneration")] func raygen_main() {
    RayDesc ray = camera_ray(params.camera);
    var hit : Hit = {};
    TraceRay(scene, SURFACE_RAY_FLAGS, 0xff, 0, 0, 0, ray, hit);
    float4 color = 0;
    if (hit.t >= 0.) {
        color = float4(hit.texel.rgb, hit.t);
    }
    film[DispatchRaysIndex().xy] = color;
}
