module material_trace;
import surface;

// 只给射向材质的路径重排。阴影 ray 跳过 closest-hit，直接完成可见性查询。
public func trace_material<Payload>(RayDesc ray, inout Payload hit) {
#if defined(MATERIAL_SER)
    // 遍历与 Invoke 使用同一个命中 payload，any-hit 的覆盖率判定保持不变。
    // 由命中对象选择当前 SBT 记录或 miss shader。
    var found = HitObject::TraceRay(scene, SURFACE_RAY_FLAGS, 0xff, 0, 1, 0, ray, hit);
#if !defined(AB_SKIP_REORDER)
    ReorderThread(found, 0u, 0u);
#endif
    HitObject::Invoke(found, hit);
#else
    TraceRay(scene, SURFACE_RAY_FLAGS, 0xff, 0, 1, 0, ray, hit);
#endif
}
