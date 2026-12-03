// 由 path_trace.slang 引入。以下为源码标量数据量，不是硬件寄存器或 continuation stack 大小。
enum PathStatus {
    Shadow,
    Scatter,
    Dielectric,
    Guide,
    Miss
};

// 24 个 32-bit 标量 / 96 B：仅在 trace_material 边界传递。
// emission_mis 为查询输入，distance 与其他字段为命中输出；miss 仅返回 status/distance。
struct MaterialHit {
    PathStatus status;
    pt::SurfacePoint endpoint;
    float3 normal_or_extinction;
    float3 color;
    float roughness, ior, metalness, thin;
    float intensity, area;
    uint instance, quad;
    float distance;
    uint emission_mis;
};

// 11 个标量 / 44 B：raygen 独占的路径状态，不传入 closest-hit。
struct PathState {
    float4 medium;
    float3 throughput, previous_point;
    float bsdf_pdf;
};

// 13 个标量 / 52 B：几何误差界、可见法线及本跳入射方向。局部坐标架按阶段重建。
struct ShadingPoint {
    pt::SurfacePoint endpoint;
    float3 normal, view;
};

// 30 个标量 / 120 B：跨阴影查询的表面状态，无资源指针，无完整 OpaqueState。
// bsdf.energy_ior==0 表示 Lambert；其余由已解码的 metalness/subsurface 决定光学 flow。
struct PreparedSurface {
    ShadingPoint point;
    openpbr::kernel::CompactOpaqueState bsdf;
};

// 14 个标量 / 56 B：仅在一个灯族的构造/评估阶段使用；阴影阶段只接收其中 40 B light。
struct DirectLightWork {
    lighting::ShadowSample light;
    float3 wi;
    float density;
};
