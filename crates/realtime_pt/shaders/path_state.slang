// 由 path_trace.slang 引入。以下为源码标量数据量，不是硬件寄存器或 continuation stack 大小。
enum PathStatus {
    Shadow,
    Scatter,
    Dielectric,
    Guide,
    Miss,
    SolarShadow,
    EmitterShadow,
    Overlay,
    LightPath
};

// 24 个 32-bit 标量 / 96 B：仅在 trace_material 边界传递。
// emission_mis 为查询输入。环境查询复用几何槽位传入波长采样键/PDF，miss 返回光谱；
// closest-hit 覆写真实几何。Guide 与普通阴影 miss 仍只返回 status/distance。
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

// 波长固定于整条路径。miss 只需采样键；不能让 N 个波长扩大命中 payload。
struct WavelengthSample {
    float u;
    uint hero;
};

// 3N+12 个标量（N=4时96 B）：消光保留16 B系数，按需展开，不跨查询保存光谱包结果。
// pdf_weights之和为1；closest-hit不接收这些数据。
struct PathState {
    SpectralPacket wavelengths, throughput, pdf_weights;
    spectral::CoefficientSpectrum extinction;
    WavelengthSample wavelength_sample;
    float3 previous_point;
    float medium_ior;
    float bsdf_pdf;
    pt::ChainCoverage chain;
};

// 13 个标量 / 52 B：几何误差界、可见法线及本跳入射方向。局部坐标架按阶段重建。
struct ShadingPoint {
    pt::SurfacePoint endpoint;
    float3 normal, view;
};

// 2N+22 个标量（N=4时120 B）：仅在表面着色阶段内存活，无资源指针，无完整 OpaqueState。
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

// 14 个标量 / 56 B：仅在一个灯族的构造/评估阶段使用；RGB灯色保留到可见性 miss。
struct DirectLightWork {
    lighting::ShadowSample light;
    float3 wi;
    float density;
};
