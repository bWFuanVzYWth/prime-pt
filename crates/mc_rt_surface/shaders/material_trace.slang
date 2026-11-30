module material_trace;
import surface;

// 只给射向材质的路径重排。阴影 ray 跳过 closest-hit，直接完成可见性查询。
public func trace_material<Payload>(RayDesc ray, inout Payload hit) {
#if defined(MATERIAL_SER)
    // 遍历中的 any-hit 读取本条射线的覆盖率种子。Invoke 继续使用经过遍历的 payload，
    // 并由命中对象选择当前 SBT 记录或 miss shader。
    var found = HitObject::TraceRay(scene, SURFACE_RAY_FLAGS, 0xff, 0, 0, 0, ray, hit);
    ReorderThread(found, 0u, 0u);
    HitObject::Invoke(found, hit);
#else
    TraceRay(scene, SURFACE_RAY_FLAGS, 0xff, 0, 0, 0, ray, hit);
#endif
}
