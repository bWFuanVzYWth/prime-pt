module first_hit;
import camera;
import material_trace;
import surface;

struct Params {
    Camera camera;
    float4 faceLight[2];
};
[[vk::binding(1, 0)]] [[vk::image_format("rgba8")]]
RWTexture2D<float4> film;
[[vk::binding(5, 0)]]
ConstantBuffer<Params> params;

static const uint MAX_LAYERS = 16;
static const float MIN_TRANSMITTANCE = 1. / 255.;

static const uint ATTRIBUTE_WORDS = 0;

struct Hit {
    float4 texel;
    uint flags;
    float t;
    bool feature;
};

[shader("miss")] func miss_main(inout hit : Hit) { hit.t = -1.; }

    [shader("closesthit")] func
    closest_hit_main(inout hit : Hit, attr : BuiltInTriangleIntersectionAttributes) {
    let instance = InstanceID();
    let primitive = PrimitiveIndex();
    let face = load_hit_face(instance, primitive);
    hit.texel =
        Surface<false, ATTRIBUTE_WORDS>.decode(face, instance, primitive, attr.barycentrics).texel;
    hit.flags = face.flags;
    hit.feature = world_feature(face);
    hit.t = RayTCurrent();
}

[shader("anyhit")] func any_hit_main(inout hit : Hit,
                                     attr : BuiltInTriangleIntersectionAttributes) {
    if (!covered<ATTRIBUTE_WORDS>(attr, CUTOUT | TRANSLUCENT))
        IgnoreHit();
}

    [shader("raygeneration")] func raygen_main() {
    RayDesc ray = camera_ray(params.camera);
    float3 color = 0;
    float remaining = 1;
    for (uint layer = 0; layer < MAX_LAYERS; ++layer) {
        var hit : Hit = {};
        trace_material(ray, hit);
        if (hit.t < 0.)
            break;
        let opacity = (hit.flags & TRANSLUCENT) != 0 ? hit.texel.a : 1;
        let direction = hit.flags >> 29;
        let light = hit.feature ? 1. : params.faceLight[direction >> 2][direction & 3];
        color += remaining * opacity * hit.texel.rgb * light;
        if (!hit.feature || (hit.flags & FEATURE_BEAM) == 0)
            remaining *= 1 - opacity;
        if (remaining <= MIN_TRANSMITTANCE)
            break;
        ray.TMin = asfloat(asuint(hit.t) + 1);
    }
    let pixel = DispatchRaysIndex().xy;
    film[uint2(pixel.x, DispatchRaysDimensions().y - 1 - pixel.y)] = float4(color, 1);
}
