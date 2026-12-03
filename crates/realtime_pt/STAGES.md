# 路径着色阶段与状态契约

入口：`shaders/path_trace.slang`；状态：`path_state.slang`；积分阶段：`path_stages.slang`。
OpenPBR 的持久状态和纯算术展开位于引擎 `openpbr/shaders/compact_opaque.slang`。

## 数据表示

下表是源码标量布局，不是物理寄存器或 RT continuation stack 大小。嵌套结构不能重复相加。

| 类型 | 数据量 | 生命周期 |
|---|---:|---|
| `MaterialHit` | 24 words / 96 B | 一次材质追踪的查询输入/命中输出 |
| `PathState` | 11 words / 44 B | raygen 的吞吐、介质和前一跳 MIS 状态 |
| `ShadingPoint` | 13 words / 52 B | 当前表面的几何误差界、法线、入射方向 |
| `CompactOpaqueState` | 17 words / 68 B | MERS 材质、能量、SSS 缩放量和提案权重 |
| `PreparedSurface` | 30 words / 120 B | 包含上面 point 与 compact BSDF，跨两次阴影查询 |
| `DirectLightWork` | 14 words / 56 B | 一个灯族的选点与评估，返回前丢弃方向和 PDF |
| `ShadowSample` | 10 words / 40 B | 一个灯族的阴影查询，消费后释放 |
| `emitter::HitTriangle` | 9 words / 36 B | 仅命中解码阶段，供位置、法线、面积 PDF 复用 |

采样器、辐射累计、bounce、初始 IOR 与当前 ray 也属于 raygen 状态，没有计入上述类型。
函数可能内联，最终活跃数据和 spill 必须用实际生成代码/捕获判断。

## 顺序与所有权

1. `trace_material → closest_hit_main → decode_hit`：读取 UV、纹理、MERS 与几何。
   三角形属性只通过 `load_hit_triangle` 读取一份，复用于命中点、法线和发光面积 PDF。
   closest-hit 不接收吞吐、介质、radiance、下一跳或两组光样本。
   `emission_mis` 是查询输入；命中返回 `distance`，miss 只返回状态与距离。
2. `arrive_at_surface`：根据实际追踪距离施加介质衰减，再使用旧路径状态累计发光 MIS。
3. `prepare_surface`：仅消费解码值。Lambert 不查能量表；不透明 PBR 至多查询一次。
   纯金属和匹配 IOR 保留零次查询路径。完整 `OpaqueState` 仅在准备函数内临时存在。
4. `sample_direct_family → evaluate_direct_response → prepare_shadow`：局部光与太阳各一次。
   短期展开 BSDF、建立坐标架；不重新读取表面纹理或能量表。只向下一阶段返回 `ShadowSample`。
5. `visible_light`：立即查询阴影、累加该族贡献，结束其样本生命周期，再进入下一灯族。
   `[loop]` 保留单一灯族消费循环；太阳和局部光继续使用各自的 PDF/MIS 与原随机维度。
6. `advance_surface`：两族结束后才展开采样状态，更新下一跳吞吐、PDF、原点和方向。
   玻璃/水独立经过 `advance_dielectric`，保留原介质交接和 eta 轮盘补偿。

`HIT_MATERIAL` 只在 closest-hit 解码使用。raygen 用解码后的 IOR、metalness、subsurface 等数值分派；
不将 raygen 的默认特化值当作当前命中记录。仅影响 BSDF 的范围不再区分 SBT 解码键，但资源目录仍保存完整范围。

## 紧凑状态的数值约束

全部保存为 FP32，没有降低概率、PDF、IOR 或几何误差界精度。
LUT 的反射补偿与方向反射率被缓存；三组 proposal 的两项权重均原样保存，包含零总能量状态。
各向同性 alpha 保存一个标量；有效 IOR 和导体补偿比例在准备阶段计算一次。
SSS 颜色由底色和一个缩放量重建，不保存独立 RGB；其余常量、kind、透过率按阶段展开。
此表示刚好覆盖 MERS 的各向同性不透明支持域，保持完整金属/SSS 混合与多次散射补偿。
漫反射统一使用余弦半球采样，允许具体路径与旧 EON 映射不同；随机维度及边缘 PDF 契约不变。
能量表的 44×32×159 RGBA16F 布局、原始数据和硬件插值均保持不变。

## 验证

引擎 GPU 测试 `mers_compact_state_preserves_observables_and_reads_energy_once`：38,880 个 case，
对照 CPU 导出的薄层颜色及通用二维 GGX oracle，检查方向、flags、68 B 布局和 LUT 调用次数。
每个 invocation 独占计数位置，不使用共享/原子计数；两次 evaluate 与一次 sample 的展开不会增加 LUT 查询。
另有 360 个解析用例检查余弦方向、SSS 两半球响应和完整边缘 PDF，与旧随机方向对齐无关。
Prime 继续运行 RR 投影/运动、材质特化、介质、天空与两类直接光测试。
