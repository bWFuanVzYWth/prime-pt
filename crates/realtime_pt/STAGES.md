# 路径着色阶段与状态契约

入口 `shaders/path_trace.slang`，阶段 `path_stages.slang`，状态 `path_state.slang`。
编译期波长包 BSDF 核在引擎 `openpbr/shaders/mers_hwss.slang`；重建、大气采样和传感器积分在 `hwss.slang`。

## 主视线体积通道

提交顺序固定为 **RR Guide（启用 RR 时）→ View Fog → PT → RR 重建 → 泛光 → 测光／DRT**。
`view_fog.slang` 独立追踪每个输入像素的空气段及一个随机距离点的太阳可见性；RR 复用 Guide 的**真实首交距离**，不读取用于镜面／折射展开的虚拟深度。非 RR 模式使用只返回几何距离的廉价 closest-hit，不进行 BSDF 解码。阴影沿用主 PT 的裁切与 OMM 规则，跳过 closest-hit。

介质、相函数及四维多重散射查询在引擎 `atmosphere_volume` 中与大气求解器共享。均匀距离样本估计 `L = T(t) * source(t) * segment_length`；太阳可见性同时调制直接与完整八阶多重散射源项；被地形或行星挡住时，只保留消光，不注入晴空 LUT 的散射光，避免洞穴漏光。消光用四点 Gauss-Legendre 求积后取指数，不随机估计透射。公式依据 [PBRT 4e 的体积散射积分器](https://pbr-book.org/4ed/Light_Transport_II_Volume_Rendering/Volume_Scattering_Integrators)，这里是主视线的独立单点源项估计，不模拟新体积路径或重算场景遮挡后的多重散射场。

表面使用 `L_air + T_air * L_surface`；未命中时 SkyView 已含完整积分，只减去近场被遮挡的直接与多重散射，保持远场天空不变。近场上限为 1024 m，并裁到真实首交／球层边界。水下相机跳过空气通道，折射或反射后的次级线段沿用原有 PT。

工作区由 `RayDispatch` 独占，按 **RR 输入分辨率**分配。每像素四个 `uint4` / 64 B，完整保存八个 FP32 辐亮度和八个 FP32 光学深度，不使用半精度或共享指数压缩。末个光学深度的符号位编码天空。Guide 临时借用第三项发布真实深度，Fog 消费并覆写整份记录，阶段间有显式内存依赖。PT 在路径查询全部结束后一次消费记录，重建当前六个波长的透射与入射；不将雾数据带入路径循环，也不改变表面路径的轮盘赌策略。

游戏设置 **Prime Aerial Perspective** 默认 On，保存到 `config/prime-pt-view-fog.txt`；离屏可用 `--no-view-fog`。批量光谱探针的自定义 raygen 不安装该前置通道，避免用一份亚像素记录作用于一次派发中的多个独立相机样本。

天空光谱表的编码为 `log(max(L, 1e-30))`，采样后用 `exp` 反解，不能再减编码下限。午夜节点贴近下限时，相减会制造远小于真实下限的 FP32 舍入残差，随后八节点的红端对数外推会将错误比值放大；这条路径也影响关闭雾的天空和间接光。

所有深度的 delta 介电事件使用引擎 `openpbr/shaders/delta_policy.slang`：将应用事件掩码后的反射／透射能量归一化为 `F=r/(r+t)`，取 `qR=sqrt(F)`、`qT=(t/(r+t))/(1+qR)`。物理响应保持不变，路径仍乘 `response/pdf`；单分支、IOR 匹配和全反射保持确定选择。薄片先保留完整吸收及多次内反射级数，再对其条件分支概率开方。每次只追踪一个分支，覆盖深层水／玻璃和离散薄片；不改变连续 GGX 提案、RR guide 的物理反照率、轮盘赌或 64 跳安全上限。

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

PBRT 可见波长分布覆盖 360..830 nm，六通道在 CDF 空间以 1/6 循环移位，整条路径保持不变。
纳米间距不均匀；传感器将原来的 470 常数替换为各通道的 1/p(λ)。
`pdf_weights` 初始均为 1/6，之后保存六种移位技术的完整路径密度之比。
这里是方向路径密度；波长 PDF 仅在最终传感器补偿，不增加常驻状态或改变轮盘赌缩放。
每跳以 `dot(pdf_weights, pdf)` 更新吞吐，再归一化密度比例，避免长路径乘积下溢；不能每跳重新平均六个 PDF。
空间 NEE/BSDF 使用原 power heuristic，光谱技术间使用 balance 权重。
RR 沿用 `sqrt(max(6 * throughput * eta²))` 的原规则，补偿初始 1/6。

PT 持久状态全部为 FP32，跨视距雾通道记录除外。IOR 与几何非色散，不加入荧光或波长转换。
大气直接输出原生 430/450/490/550/570/610/650/670 nm 八节点，保留完整高度、多重散射及太阳高度角布局。
节点间采用 log-log 插值；360..430 与 670..830 nm 沿端点斜率外推。这不是任意波长重新求解。
物理谱密度与归一化重建谱在 CIE 边界换算单位，不经过 RGB 压缩。
能量表 44×32×159 RGBA16F 的布局、数据和硬件插值保持不变。

## 验证

四波长 GPU 对照包含 4,860 个 case，与四个单色闭包分别比较响应、完整边缘 PDF、hero 方向、离散质量、68 B 状态和能量表查询次数。
原紧凑核的 38,880 个对照及 360 个余弦/SSS 解析用例保留。
Prime 验证 RR 投影/运动、材质、介质和两类直接光；大气既保留原 RGB SkyView 参考，也独立验证原生谱的 CIE 积分。
观看条件另验证太空太阳 RGB 中性和 5° 低空太阳保留暖色；参考白点不随当前太阳高度或天空像素重算。
低 spp 光谱转换后允许负 RGB，定性颜色检查采用足够 spp；局部光与太阳的可加性仍使用单次采样检查。

## RR 光路身份与反射反照率

`rr_guides.slang` 独立于随机 PT 分支，主光路沿离散界面优先透射，另一路在首界面强制反射，后续沿原确定光路继续。首帧也完整追踪，向 SDK 的 `ReflectedAlbedo` 输出反射光路第一个非离散交点的线性 BT.709 底色；天空输出零。新增反照率图使用 RGBA32F，不把它混入水／玻璃自身的 `SpecularAlbedo`。

两条光路分别按其运动向量和前后帧 jitter 查找上一帧的有效双线性足迹，任一路径不匹配即写 `DisocclusionMask=1`；两路都匹配才为零。记录为每条光路 128 位有序指纹，包含各个界面及终点的几何、放置、UV、材质参数、光学法线和动画状态，不依赖 TLAS 实例编号的临时排列。几何／放置变化保守拒绝历史，不声称已恢复运动实体的上一帧姿态。投影失败、达到 64 跳安全预算或全局历史重置也拒绝历史。

实际 RGB sprite 时间线来自捕获包，含资源包覆盖，和 MERS／法线动画分别检查。保持帧、重复引用同一帧不会因 tick 增加而作废；插值权重改变会作废。粒子尚未提供独立 atlas clock，其动画保守逐帧失效。没有命中的动画材质不影响该像素。

引擎重建会话独占两份身份缓冲，每输入像素合计 64 B，只有 GPU 提交成功后才交换读写；分辨率／重建模式变化重新初始化。掩码为 R8_UNORM，仅有 0／1 两种语义。SDK 接收／转交可选输入的契约不等于当前网络一定利用它；画质收益须通过独立对照判断。

输入定义：[Streamline 2.14.16](https://github.com/NVIDIA-RTX/Streamline/blob/v2.14.16/include/sl_core_types.h)，实际转交逻辑：[sl.dlss_d](https://github.com/NVIDIA-RTX/Streamline/blob/v2.14.16/source/plugins/sl.dlss_d/dlss_dEntry.cpp)。
