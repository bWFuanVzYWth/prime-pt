# 路径着色阶段与状态契约

入口 `shaders/path_trace.slang`，阶段 `path_stages.slang`，状态 `path_state.slang`。
编译期波长包 BSDF 核在引擎 `openpbr/shaders/mers_hwss.slang`；重建、大气采样和传感器积分在 `hwss.slang`。

## 数据表示

以下按默认N=6列出源码标量布局，不是物理寄存器或 RT continuation stack 大小。嵌套结构不能重复相加。

| 类型 | 数据量 | 生命周期 |
|---|---:|---|
| `MaterialHit` | 24 words / 96 B | 一次材质追踪的查询输入/命中输出；RGB 只是源资产表示 |
| `PathState` | 29 words / 116 B | 波长、消光、吞吐、完整路径密度比例与前一跳 MIS |
| `ShadingPoint` | 13 words / 52 B | 几何误差界、法线、入射方向 |
| `openpbr::hwss::State` | 21 words / 84 B | 两份六通道反射率、材质标量及共享能量 |
| `PreparedSurface` | 34 words / 136 B | 包含 point 与 BSDF，跨两次阴影查询 |
| `DirectLightWork` | 14 words / 56 B | 一个灯族的选点与评估 |
| `SpectralShadow` | 13 words / 52 B | 一个灯族的几何阴影和六通道贡献 |
| `hwss::Evaluation` | 13 words / 52 B | 六通道响应、边缘密度与事件 |
| `hwss::Sample` | 16 words / 64 B | 一次散射阶段的方向与评估 |
| `hwss::Weights` | 36 words / 144 B | 一次评估/选样内重建，不跨阴影查询 |
| `emitter::HitTriangle` | 9 words / 36 B | 命中解码时复用位置、法线和面积 PDF |

采样器、六通道累计、bounce、初始 IOR 和 ray 没有计入上述类型。
函数可能内联，活跃数据和 spill 应以实际生成代码/捕获为准。

## 顺序与所有权

1. `trace_material → closest_hit_main → decode_hit`：三角形属性读取一次，复用于命中点、法线和发光面积 PDF。closest-hit 不接收波长、吞吐、介质或辐射累计；`emission_mis` 是输入，命中后返回距离和材质。
2. `arrive_at_surface`：按实际距离施加六通道 Beer 衰减，RGB 发光体在此重建光谱，再用旧路径 PDF 累计发光 MIS。
3. `prepare_surface`：RGB 底色重建为六通道反射率。薄层 SSS 先由原 MERS 映射得到 RGB 反射率，再独立重建光谱；不能交换非线性重建与 SSS 缩放。Lambert 不读能量表；PBR 至多读一次，纯金属与匹配 IOR 零次。能量数据由六通道共用。
4. `sample_direct_family → evaluate_direct_response → prepare_shadow`：只展开一个灯族。局部 RGB 灯重建光谱，太阳直接读取原生谱。BSDF 只做算术，不重读表面纹理或能量表；返回六通道 `SpectralShadow`。
5. `visible_light`：一次几何阴影后立即累计该族贡献，结束其工作状态，再处理另一族。保留顺序循环、各自 PDF/MIS 与原随机维度。
6. `advance_surface`：两族结束后，hero lane0 决定唯一出射方向。六通道各自评估完整边缘 PDF，更新完整路径密度比例和吞吐。玻璃/水经过 `advance_dielectric`，使用非色散 IOR、六通道吸收与原 eta 轮盘补偿。
7. 路径结束后执行 CIE XYZ 积分，直接转换线性 BT.709。Earth 的太空太阳源谱与 RGB 灯统一为 D65，不再施加全局 Bradford 适应；大气按原生八节点重建传输系数后乘完整 D65，保留完整多重散射。两个原生 float4 组均参与完整求解；胶片、显示和 RR guide 继续使用 RGB，默认路径传输和介质状态仍为 PBRT 六通道。

`HIT_MATERIAL` 只在 closest-hit 解码使用，raygen 根据实际解码值分派。RR guide 的 RGB 是去噪元数据，不参与光谱传输。

## 采样与数值契约

PBRT 可见波长分布覆盖 360..830 nm，六通道在 CDF 空间以 1/4 循环移位，整条路径保持不变。
纳米间距不均匀；传感器将原来的 470 常数替换为各通道的 1/p(λ)。
`pdf_weights` 初始均为 1/4，之后保存四种移位技术的完整路径密度之比。
这里是方向路径密度；波长 PDF 仅在最终传感器补偿，不增加常驻状态或改变轮盘赌缩放。
每跳以 `dot(pdf_weights, pdf)` 更新吞吐，再归一化密度比例，避免长路径乘积下溢；不能每跳重新平均四个 PDF。
空间 NEE/BSDF 使用原 power heuristic，光谱技术间使用 balance 权重。
RR 沿用 `sqrt(max(4 * throughput * eta²))` 的原规则，补偿初始 1/4。

持久状态全部为 FP32。IOR 与几何非色散，不加入荧光或波长转换。
大气直接输出原生 450/510/580/650 nm 四节点，保留完整高度、多重散射及太阳高度角布局。
节点间采用 log-log 插值；360..450 与 650..830 nm 沿端点斜率外推。这不是任意波长重新求解。
物理谱密度与归一化重建谱在 CIE 边界换算单位，不经过 RGB 压缩。
能量表 44×32×159 RGBA16F 的布局、数据和硬件插值保持不变。

## 验证

四波长 GPU 对照包含 4,860 个 case，与四个单色闭包分别比较响应、完整边缘 PDF、hero 方向、离散质量、68 B 状态和能量表查询次数。
原紧凑核的 38,880 个对照及 360 个余弦/SSS 解析用例保留。
Prime 验证 RR 投影/运动、材质、介质和两类直接光；大气既保留原 RGB SkyView 参考，也独立验证原生谱的 CIE 积分。
观看条件另验证太空太阳 RGB 中性和 5° 低空太阳保留暖色；参考白点不随当前太阳高度或天空像素重算。
低 spp 光谱转换后允许负 RGB，定性颜色检查采用足够 spp；局部光与太阳的可加性仍使用单次采样检查。
