module view_fog_packet;
import spectrum_packet;
#include "spectrum_config.slangh"

// 布局由有效通道数决定；以 uint4 读写，N=4 时两个块 / 32 B。
public static const uint FOG_PACKET_BLOCKS = (2u * SPECTRAL_CHANNELS + 3u) / 4u;
/// 同一像素、同一样本的波长投影；light 已包含天空修正符号与 1/N。
public struct FogPacket {
    public SpectralPacket transmission, light;
};
/// Guide 的临时几何结果；Fog 发布后同一存储区成为 FogPacket。
public struct FogDepth {
    public float distance;
    public bool sky;
};
/// Guide 只写本像素首块；调用方建立 Guide → Fog 的 shader 内存依赖。
public func store_fog_depth(uint4 *records, uint index, FogDepth depth) {
    records[FOG_PACKET_BLOCKS * index] = uint4(asuint(depth.distance), uint(depth.sky), 0, 0);
}
/// Fog 在覆写本像素之前消费真实首交，不使用 RR 的虚拟反射／折射深度。
public func load_fog_depth(uint4 *records, uint index) -> FogDepth {
    let value = records[FOG_PACKET_BLOCKS * index];
    return {asfloat(value.x), value.y != 0};
}
/// 每像素唯一写入者；覆盖包括填充在内的全部块，全部有效 lane 保留 FP32。
public func store_fog_packet(uint4 *records, uint index, FogPacket value) {
    uint4 blocks[FOG_PACKET_BLOCKS];
    [unroll] for (uint b = 0; b < FOG_PACKET_BLOCKS; ++b) blocks[b] = uint4(0);
#define F(i)                                                                                       \
    blocks[i / 4][i % 4] = asuint(packet_lane(value.transmission, i));                             \
    blocks[(SPECTRAL_CHANNELS + i) / 4][(SPECTRAL_CHANNELS + i) % 4] =                             \
        asuint(packet_lane(value.light, i));
    PACKET_EACH(F)
#undef F
    [unroll] for (uint b = 0; b < FOG_PACKET_BLOCKS; ++b) records[FOG_PACKET_BLOCKS * index + b] =
        blocks[b];
}
/// PT 结束时一次读完；记录与本帧波长样本绑定，不跨帧或跨 TraceRay 保活。
public func load_fog_packet(uint4 *records, uint index) -> FogPacket {
    uint4 blocks[FOG_PACKET_BLOCKS];
    [unroll] for (uint b = 0; b < FOG_PACKET_BLOCKS; ++b) blocks[b] =
        records[FOG_PACKET_BLOCKS * index + b];
    FogPacket result = {};
#define F(i)                                                                                       \
    packet_set(result.transmission, i, asfloat(blocks[i / 4][i % 4]));                             \
    packet_set(result.light, i,                                                                    \
               asfloat(blocks[(SPECTRAL_CHANNELS + i) / 4][(SPECTRAL_CHANNELS + i) % 4]));
    PACKET_EACH(F)
#undef F
    return result;
}
