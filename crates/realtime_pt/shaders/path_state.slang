// 由 path_trace.slang 引入。以下为源码标量数据量，不是硬件寄存器或 continuation stack 大小。
enum PathStatus {
    Shadow,
    Scatter,
    Dielectric,
    Guide,
    Miss
};

// 常规命中 24 个 32-bit 标量 / 96 B；独立 RR guide 再携带 16 B 身份指纹。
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
#if OPTICAL_GUIDES
    uint4 identity;
#endif
};

// 4N+5 个标量（N=4时84 B）：固定波长包、介质/吞吐、整条路径密度比例及前一跳MIS。
// pdf_weights之和为1；closest-hit不接收这些数据。
struct PathState {
    SpectralPacket wavelengths, extinction, throughput, pdf_weights;
    float3 previous_point;
    float medium_ior;
    float bsdf_pdf;
};

// 13 个标量 / 52 B：几何误差界、可见法线及本跳入射方向。局部坐标架按阶段重建。
struct ShadingPoint {
    pt::SurfacePoint endpoint;
    float3 normal, view;
};

// 2N+22 个标量（N=4时120 B）：跨阴影查询的表面状态，无资源指针，无完整 OpaqueState。
// bsdf.ior==0 表示 Lambert；其余由已解码的 metalness/subsurface 决定光学 flow。
struct PreparedSurface {
    ShadingPoint point;
    openpbr::hwss::State bsdf;
};

// N+7个标量（N=4时44 B），一个灯族的逐波长贡献；几何阴影只查询一次。
struct SpectralShadow {
    float3 origin, direction;
    SpectralPacket contribution;
    float limit;
};

// 14 个标量 / 56 B：仅在一个灯族的构造/评估阶段使用；RGB灯色在此边界重建光谱。
struct DirectLightWork {
    lighting::ShadowSample light;
    float3 wi;
    float density;
};
