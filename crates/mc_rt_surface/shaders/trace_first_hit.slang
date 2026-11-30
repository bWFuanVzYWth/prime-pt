struct Hit {
    uint instance, primitive;
    float2 bary;
    float t;
};
static const uint MISS = 0xffffffffu;

[shader("miss")] func miss_main(inout hit : Hit) { hit.primitive = MISS; }

    [shader("closesthit")] func
    closest_hit_main(inout hit : Hit, attr : BuiltInTriangleIntersectionAttributes) {
    hit.instance = InstanceID();
    hit.primitive = PrimitiveIndex();
    hit.bary = attr.barycentrics;
    hit.t = RayTCurrent();
}

func trace_camera(ray : RayDesc) -> Hit {
    var hit : Hit = {};
    TraceRay(scene, SURFACE_RAY_FLAGS, 0xff, 0, 0, 0, ray, hit);
    return hit;
}
