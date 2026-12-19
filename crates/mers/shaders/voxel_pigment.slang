module voxel_pigment;

/// 对原版染色玻璃的单面线性 BT.709 透射率，将相对最亮通道的光学厚度加倍。
/// 保持峰值和中性灰，任何通道均不增亮。全黑也走中性分支，避免除零。
public func pigment_transmission(float3 t) -> float3 {
    let peak = max(max(t.x, t.y), t.z);
    return peak == min(min(t.x, t.y), t.z) ? t : t * t / peak;
}
