# Prime PT

将 laser-engine 与 prime_pt 放在同一父目录。Cargo 从 `../laser-engine` 加载本地引擎依赖。

Rust workspace 中，`crates/minecraft` 是 Minecraft 的原生接口，`crates/prime_pt` 的 App 持有每次开启期间的渲染器、宿主设备借用、地形及捕获计划，`crates/terrain` 实现静态方块模型、流体、颜色、section 捕获规划与网格发布数据，`crates/instances` 构建下落方块、粒子、生物部件及掉落／手持物品的模板目录并持有皮肤，按三段独立的变换流发布实例，`crates/renderer` 负责引擎适配、回放输出与实时提交，引擎的 `voxel_pt` 实现单路径和首表面路径分裂两种模式的 OpenPBR 路径追踪。`crates/vanilla_rt` 单独追踪首命中并合成透明层并按方块面朝向着色。两者通过引擎的 `voxel_surface` 复用 Minecraft 的位置种子、模型变体选择、纹理旋转和图集采样。Fabric 客户端使用 Gradle 默认目录 `src/main/java` 和 `src/main/resources`。

旧版 frame.bin 读取器和命令见历史提交 2a3eef6。当前回放使用下文的 section 导出与离屏 app。

## Fabric 发布包和游戏内测试

在 Windows x86-64 上从本目录运行。构建需要 JDK 25、Rust 工具链和支持 EXT SER 指令的 Slang 编译器。已验证 Slang 2026.20，可通过 `SLANGC` 指定其可执行文件。发布构建还需要 Vulkan SDK 的 `spirv-opt`（可用 `SPIRV_OPT` 指定）。Gradle 默认打包 release DLL，`-PnativeProfile=debug` 可保留调试信息。Rust 与 Slang 均使用 O3，release 额外启用 Rust fat LTO 并剥离符号及着色器调试信息。模组直接借用宿主 Vulkan 设备，独立离屏工具通过 `prime_renderer/offscreen` 创建设备。

```powershell
.\gradlew.bat build publish
.\gradlew.bat runClient
```

`build/libs/prime-pt-0.1.0.jar` 可直接放入 Minecraft 26.3 客户端实例的 `mods` 目录。使用 Fabric Loader 0.19.5、Java 25 和 Vulkan 图形后端，可在启动器 JVM 参数中加上 `--enable-native-access=ALL-UNNAMED`。`publish` 将同一 JAR 和 Maven 元数据发布到本地 `build/repository`，坐标为 `dev.laser:prime-pt:0.1.0`。

`runClient` 从发布 JAR 加载模组并进入主菜单。测试环境的设置、日志和存档保存在本目录的 `run` 下。可以在游戏中创建存档，或将包含 `level.dat` 的存档目录复制到 `run/saves`。已有测试存档时可直接进入世界。

VS Code 工作区关闭 Java 自动编译，由 Gradle 的 `build` / `runClient` 统一生成 class，避免 IDE 与 Gradle 同时写入 `build/classes/java/main`。`jar` 会核对包内 Mixin 配置对应的类；缺失时在构建阶段报错，不能将不完整的 JAR 交给客户端。

```powershell
.\gradlew.bat runClient "-Pworld=Shader Test"
```

视频设置的 **Prime PT · 渲染** 栏默认开启 **路径追踪**，**DLSS 光线重建** 默认为 **自动**。实时模式默认 1 spp，设备或驱动不支持 DLSS RR 时使用原分辨率路径追踪。可通过 **路径追踪模式** 切换到 **离线快照**。关闭路径追踪时，开启 **光追可见性** 会保留原版光照并用光线追踪寻找可见表面，关闭则恢复原版光栅渲染。设置保存在 `config/prime-pt.properties`，旧版配置不再读取。开启后以玩家的三维位置规划多个 4×4×4 section 批次。三个轴都按世界网格对齐，垂直范围裁剪到当前维度。当前实时几何使用 LOD0。

从实时 PT 切到 **离线快照** 时，Prime 锁定最后一次实时测光，固定场景、相机、日照和纹理。首帧即以完整窗口分辨率开始独立累积，每帧 1 spp，忽略泛光和 DLSS RR，无需等所有区块建完。手动曝光补偿仍可调节。直接以离线模式冷启动时，先等首批可见区块。调整窗口尺寸会重新开始累积，测光仍保持冻结。游戏逻辑照常运行，切回实时后继续处理世界更新并恢复实时设置。离线快照随世界会话结束。

在路径追踪下按 **F2**，`screenshots` 目录会同时生成同名的 PNG 和 EXR。PNG 沿用原版截图。EXR 是显示变换、曝光补偿和泛光之前的线性 RGB，每通道 32 位浮点，不包含游戏界面。启用 DLSS RR 时导出重建后的图像。关闭路径追踪后仅保留原版截图行为。

视频设置中点击 **重置所有 Prime PT 设置** 并确认，或执行 `/pt reset`，可恢复全部模组默认值，包括开启路径追踪、自动 DLSS RR 和镜面链采样。原版游戏设置不变。

**采样** 使用平方启发式 MIS 和平方根路径存活概率。透明界面在普通采样时以 √F 的概率选取反射，其中 F 为菲涅尔反射率。首表面路径分裂时，若两种事件均可行则各取一路，后续反弹恢复普通采样。

**反弹上限** 按每条主路径的射线数计算。相机 → A 计 1 次，相机 → A → B 计 2 次。首表面分裂后的路径各自计数。阴影查询不占用次数，最后一次命中仍计算自发光和直接光。实时 PT（含 DLSS RR）默认 16，离线快照默认 64，可分别用 `/pt realtime_bounces 16` 和 `/pt offline_bounces 64` 修改。调整当前档会清空旧累积，离线相机与测光保持冻结。调整另一档不打断当前画面。

**首表面路径分裂**（2 spp）默认关闭，可用 `/pt primary_split on` 在实时 PT（含 DLSS RR）中启用。两个光追 pass 共用相机采样点和波长包。只要首表面同时有界面反射和进入材质内部的提案，就各采一条。界面反射包括粗糙高光，内部路径包括漫反射、次表面散射和透明折射。纯金属、纯漫反射或全反射等单一有效分支由两条路径共同采样。后续反弹仍使用普通提案。两条路径按完整混合 PDF 加权，第二个 pass 在显示变换或 RR 之前输出线性均值。关闭时沿用 1 spp 管线，离线快照始终保持原采样路径。

**镜面链采样** 默认开启，用于减少玻璃等介质反射和折射产生的焦散噪点。实时 PT、DLSS RR 和离线快照共用此设置。修改时重建管线并重置累积。用 `/pt specular_chain off` 关闭。离屏应用使用 `--specular-chain`。

沿轴对齐的光滑玻璃反推太阳方向时，反射只翻转法向分量的符号，折射只改变光学方向向量（折射率乘单位方向）的法向分量。对空气和折射率 1.5 的玻璃，空气中最多有 8 个候选方向，玻璃中最多有 24 个。每个连续散射点从这些方向中抽一个，按真实几何继续反射或折射，只有经过至少一个介质界面并最终命中太阳盘才贡献日光。如果太阳中心位于界面的入射侧，辅助链用平方根概率提高反射分支的采样频率，其他情况用线性菲涅尔概率。主路径与镜面链共用当前模式的深度上限。镜面链从散射点开始按剩余深度追踪，不扣减主路径的次数。镜像盘重叠时密度相加。

该策略减少小太阳盘引起的孤立亮点，会增加射线开销。天空、局部灯、未经过介质的日光和相机直接看到的镜像沿用原有积分。水、不同折射率的组合或非轴对齐界面可能需要其他方向，原 PT 仍负责提案范围之外的贡献。当前只对太阳盘做专门采样。

游戏内输入 `/pt` 查看设置命令，按 Tab 补全。`/pt primary_split` 显示当前设置，`/pt primary_split on` 启用首表面路径分裂。菜单提示、命令补全、配置和重置使用同一份设置定义。

输入 `/pt status` 查看当前后端、管线、光追输入尺寸（`trace`）、输出尺寸（`output`）、RR 档位、每帧采样数、OMM、SER 和建网状态。原版模式下会注明关闭、等待设备或初始化失败等原因。场景支持程度和所在维度不触发模式切换。要手动使用原版渲染，关闭 `path_tracing` 和 `ray_traced_visibility`。

| 类别 | 命令名与配置键 | 可用值 |
| --- | --- | --- |
| 渲染 | `path_tracing`、`ray_traced_visibility` | `on` / `off`。后者只在路径追踪关闭时生效 |
| 渲染 | `mode` | `realtime` / `offline`，仅命令和菜单可用，不写入配置 |
| 渲染 | `dlss_rr` | `auto` / `off` |
| 渲染 | `dlss_mode` | `dlaa` / `quality` / `balanced` / `performance` / `ultra_performance` |
| 采样 | `primary_split`、`specular_chain` | `on` / `off` |
| 采样 | `realtime_bounces`、`offline_bounces` | 1..256 |
| 性能 | `omm`、`ser` | `auto` / `off` |
| 性能 | `mesh_budget` | 每帧 1–64 个虚拟区段，默认 8 |
| 诊断 | `mesh_paused` | `on` / `off`，暂停新请求，仅本世界有效 |
| 光照 | `latitude`、`solar_longitude` | 分别为 −90–90°、0–359°，输入整数 |
| 光照与显示 | `view_fog`、`seamless_glass`、`bloom` | `on` / `off` |
| 显示 | `exposure_ev` | −4 到 +4 EV，按 0.05 EV 取整 |
| 显示 | `hue_recovery`、`saturation_adjustment` | 分别为 0–100%、−100% 到 +100%，输入整数 |

例如 `/pt primary_split on` 对应 `primary_split=on`，`/pt exposure_ev -1.25` 对应 `exposure_ev=-1.25`。缺省项使用默认值。离屏命令行的长选项使用连字符，`--dlss-rr` 启用性能档光线重建，`--specular-chain` 启用常规离屏 PT 的镜面链采样。离屏 PT 用 `--bounces 1..256` 指定上限，默认 64，启用 `--dlss-rr` 时默认 16。离屏工具不提供实时首表面路径分裂。

实时 PT 和光追可见性模式按原版选择形状和破坏进度显示选框与裂纹。离线快照不包含这两项提示。箱子、末影箱、潜影盒、旗帜、头颅、饰纹陶罐、潮涌核心和铜傀儡像使用原版方块实体模型。船、矿车、经验球、已点燃的 TNT、投射物和展示实体使用原版提交的面片。鱼线沿原版路径生成朝向相机的窄面。没有普通物品模板的掉落物（如盾牌）也使用这条路径。牵引绳、发光描边和特殊着色效果尚未完整支持。下载皮肤无法从本地资源目录解析时，玩家使用匹配手臂宽度的默认外观。

告示牌文字、物品展示框、地图、画和信标光柱进入光追场景。发光物品继续参与局部灯光采样。文字和信标光柱允许阴影射线穿过，牌板和信标底座仍会投影。

引擎的 `voxel_material` 提供 MERS 通道、动画帧、mip 平面与辅助图。`crates/mers` 只负责宿主捕获包解析、介质匹配与 Java 26.3 的 1,841 项原版预设。`crates/labpbr` 将 LabPBR 镜面和法线编码解码成同一套数据类型。原版注册表来自旧 Prime 的冻结资源，按 block/item 图集的实际 sprite ID 与独立动画时钟查找，使用命中底色所选的同一纹素。MERS alpha 是次表面散射权重。实时路径对薄片使用薄层 SSS，厚表面或厚度未知时将该份额回退为原底色的漫反射，保留界面反射和金属度。辅助图提供切线法线、分布粗糙度和 IOR。原版纹理被资源包覆盖时保留宿主贴图。重新打包使用 `python scripts/import_vanilla_pbr.py <旧项目的vanilla_pbr目录> <26.3原始客户端JAR>`，来源锁和许可随数据保存在 `crates/mers/assets/vanilla_pbr`。

Realtime PT 在游戏中读取相机所在位置的太阳角，回放读取捕获的太阳方向。主世界使用引擎 Earth 八阶散射天空和经过大气消光的太阳。天空在 miss 中查表，日光按有限角半径的圆盘采样。海平面对应 0.5 km。太阳仰角或观察高度改变时，在光追设备上用原始 Earth 标定重新生成 256×256 的 RGBA32F SkyView。离屏工具可用 `--sun X,Y,Z` 指定太阳方向。命中原版方块或物品图集的已登记纹素时，使用 OpenPBR 计算散射、显式日光和局部面光源的 MIS 权重。其余不透明表面使用 Lambert，树叶等镂空纹理按 alpha 阈值裁切。水和玻璃使用光滑介电界面，按 Fresnel 采样反射和折射，超过临界角时全反射。水的折射率为 1.333，玻璃为 1.5。水和染色玻璃按实际传播距离计算 Beer–Lambert 吸收，玻璃窗格使用模型厚度。水采用 360–830 nm 的实测纯水吸收谱，一格为一米，尚未模拟水中体散射。上游提供封闭、绕序向外的介质模型。每条路径只保存当前介质，反射时保留，正面透射时切换为材质内部，背面透射时切换为空气。局部灯穿过折射面的贡献由路径采样。地形、实体和粒子的纹理及乘色分别按 sRGB 解码，转换到线性 Rec.2020 后重建光谱。局部光源沿用资源提供的色彩和强度。游戏、回放和离屏输出都由引擎测光、适应曝光并用 Prime DRT 生成 sRGB 图像。

**无缝玻璃** 默认开启。玻璃方块和玻璃板的颜色和透明度统一取正面纹理中心，包括有独立贴图的窄边。用 `/pt seamless_glass off` 恢复逐纹素染色和纹理边框，离屏回放用 `--no-seamless-glass`。切换后实时重建与离线快照从新历史开始，无需重建区块。

染色玻璃和玻璃板在抛光界面上增加受光的颜料层，体吸收由图块中心标定。薄板在亮背景前过滤透射光，在暗背景前反射环境光。玻璃本身不会因此发光。光线在玻璃内传播越远，吸收越强。同材质连片的内部不重复叠加表面，显式配对的介质接缝只保留两侧的体吸收和界面光学。普通玻璃、遮光玻璃和水不加颜料。

每次散射由 closest-hit 解码材质，raygen 采样光源和下一跳，追踪阴影，并逐波长累加可见样本的贡献。路径在当前顶点终止时仍会结算直接光。每个有连续 BSDF 分量的顶点分别采一个局部面光源和一个太阳盘方向，各自查询可见性。局部灯通过 GPU 两级树按接收点选择实例与发光面，再用 Walker–Vose 别名表按线性发光亮度抽取纹素，并在纹素内抖动。表按资源代生成，动画按帧时长平均，当前帧决定实际辐射。重复纹理先选单元，着色器按命中三角形的实际面积换算 PDF。完整纹理映射保留 1/32 的均匀分量，截取子区域时提高该分量。直接光与 BSDF 下一跳命中同一光源的贡献使用 MIS 合并。夜间和无太阳的维度也会追踪局部灯。

默认每像素每帧发出一条带抖动的相机射线。开启首表面路径分裂时，两路共享相机抖动。采样使用引擎的 Cycles Pure Sobol，每个完整采样组结束后更换扰乱种子。默认 Sobol 组长为 256，路径从第 2 次命中开始按吞吐量轮盘终止，到达当前反弹上限后停止。PT 每个 quad 另存 48 B 顶点及 4 B 发光强度，用于重建交点、计算安全偏移与读取自发光。光追入口和阶段契约见 [voxel_pt](../laser-engine/crates/voxel_pt/STAGES.md)，历史测量见 [HWSS](docs/hwss/HWSS.md)。

光谱传输采用 **PBRT SampleVisible、4 通道共路径 HWSS**，沿路径保留各波长响应与混合密度，
传感器按 `1/(N*p(λ))` 积分为 XYZ，再直接转换为线性 BT.709。
太空太阳与 RGB 灯统一使用 D65，取消全局太阳白点适应；大气直接消费完整多重散射的原生光谱解，
大气独立求解 **440/470/600/660 nm 四波段**，先重建传输系数再乘完整 D65 谱，保留大气消光造成的日落暖色。大气固定节点与路径随机波长是两个独立的采样维度。
波长分布和路径权重的依据见 [color 数据说明](../laser-engine/crates/color/data/README.md#可见光采样出处) 和 [OpenPBR HWSS](../laser-engine/crates/openpbr/README.md#hwss-共路径入口)。原光谱扫描脚本与选项见提交 `2a3eef6`。

动态物品复用原版烘焙四边形、掉落堆叠与手持变换；资源代初始化预建几何，逐帧只发布变换、乘色和原生光源等级。物品皮肤直接引用方块／物品图集，消费相同 MERS 发光遮罩和动画时钟，进入局部面光源采样并投射阴影；遮罩的提案权重与物品整体的原生发光分开，避免让火把柄等非发光部分一起发亮。生物补采成年／幼年羊毛模型，保留染色、剪毛与吃草动画。特殊 renderer 的自定义几何仍不在普通烘焙物品通道内。

Vanilla RT 使用当前维度的 `CardinalLighting` 调节方块和流体的纹理颜色。主世界顶面、南北面、东西面和底面的亮度系数分别为 1.0、0.8、0.6 和 0.5。方块优先采用模型指定的着色方向。每面沿用原有属性字中的三位，建网时无需邻域亮度采样。水和半透明材质按图集 alpha 从前向后合成，每条相机射线最多处理 16 层可见表面，剩余透射率降至 1/255 时提前结束。粒子和生物保持首命中裁切。

## 区块上传卡顿基准

在项目根目录运行。需要 Python 3、JDK 25、Rust 和支持 Realtime PT 的 Vulkan 设备。`--world` 可指定本机的 26.3 主世界，默认读取 `run/saves/New World` 的世界配置和数据包。客户端在临时目录启动，退出后删除临时存档。

```powershell
python scripts/bench_upload.py --output output/benchmarks/baseline.json
python scripts/bench_upload.py --baseline output/benchmarks/baseline.json --output output/benchmarks/current.json
```

基准用固定种子填充 4×4×4 个相邻的 64³ 虚拟 section。16,777,216 个位置各以 50% 概率放置石头，其余和域外一圈为空气。数据源是原版 `LevelChunk`，经过游戏捕获、FFM、Rayon 建网、材质打包、Vulkan 上传、BLAS 构建、TLAS 发布和实际绘制。夹具生成、资源目录安装和三帧绘制预热在计时前完成。运行时验证 64 个互不重复的完整请求，并逐帧核对可见实例数恰好等于上一帧末累计捕获的数量。

默认 `--seed 227 --mesh-budget 2`。基准在隔离配置中固定使用原生分辨率的实时 PT（1 spp），关闭 DLSS RR、首表面路径分裂和镜面链采样。脚本核对实际渲染模式、采样开关及建网预算。工作负载格式已升至第 2 版，旧基线需要重跑。JSON 保留逐帧采样、帧间隔 P50/P95/P99/最大值、发布吞吐量和末帧 fence 等待。总耗时从第一次捕获计到末帧 GPU 完成。帧间隔从本帧进入捕获计到下一帧进入捕获。`host_upload_ms` 是渲染线程录制区块几何及光源上传的耗时，已包含在调用它的阶段内。对比时保持设备、驱动、后台负载与参数一致。`--max-regression-pct` 可为总耗时和帧间隔 P95 设置回归容许涨幅，超出时脚本以非零状态退出。

`stages_ms` 的分位数摘要覆盖槽建网、矩形合并、几何列拼装、材质准备和提交前的 fence 等待。材质准备内再记录解码、按 SBT 记录分段、段内属性编码和最终缓冲拼装。`*_peak_ns` 取同一帧内单个虚拟 section 的最大耗时，各阶段可属于不同区块。`batch_ns` 记录消费帧等待上一批及录制上传的墙钟时间，已与相邻帧重叠的计算时间不计入。`geometry` 给出累计四边形数、非空 SBT 段数和着色属性字节数。原始样本在 `frames` 中，时间单位为纳秒。`first_capture_ms` 单列首个加载帧的捕获耗时，`later_capture_ms` 汇总其余加载帧，仅有一帧时为 `null`。`raw_copy_ns` 是游戏线程复制原始调色板和压缩存储的墙钟时间，包含在 `capture_ns` 中。`capture_packet_bytes` 汇总加载期间经过 FFM 的区块包大小。

加上 `--verify-capture` 会在计时结束后，使用原版 API 逐项核对解码后的 18³ 邻域、草色等四个颜色通道和六向面遮挡。夹具覆盖全局调色板、负坐标、世界上下界、不同群系交界和两种树叶设置。

带上 `--scene mixed` 可在相同的占用位置加入草方块、楼梯和水，并在平原与沼泽间切换，覆盖多材质段、流体和生物群系混色。基线对比会检查场景参数和输出几何计数。

```powershell
python scripts/bench_upload.py --scene mixed --verify-capture --output output/benchmarks/mixed.json
```

`slot_stages_ms` 汇总 4,096 个原版 16³ 槽的邻域解包、着色层扫描、生物群系颜色、方块及流体建网和面索引耗时。`band_stages_ms` 汇总每个矩形带的输入收集、排序以及分解与输出。`first_ready_ns` 和 `receive_wait_ns` 均记录消费帧等待上一批完整结果的时间。`process_cpu` 用 JVM 进程（含 Rust）的 CPU 时间除以实际帧间隔得到平均占用的逻辑核数。并行任务的墙钟分位数包含调度影响，不能相加计算帧耗时。

`--verify-capture` 还会比较预计算面模板与通用模型生成的完整槽网格，然后对五个冻结的原版输入分别预热 3 次、采样 31 次。`kernel_bench_ms` 记录数据包解析、单槽 18³ 解包、着色层扫描、请求全部 17 层颜色和 20,000 对状态遮挡查询的独立分布。单一群系沿用生产路径复用颜色平面。这些采样在末帧 GPU 完成后执行。

真实存档回归使用完整的单人存档副本、客户端区块流和当前 `run/config` 的渲染模式。下面的命令记录有效视距 32、构建预算 8 下的 60 秒。前 25 秒留在进图位置，随后在副本中切换旁观者并向东传送 512 格。加上 `--fly` 改为用原版前进输入持续向东飞行。两种路线都使用真实相机。输出目录必须是新目录。

```powershell
python scripts/profile_world.py --world "run/saves/New World" --output output/benchmarks/world-32x8
```

`world-profile.tsv` 保存逐帧墙钟、JVM 进程和渲染线程 CPU、已到达列数、捕获、原生批次、退役、RR 准备与提交耗时。`retire_geometry_ns` 是退役循环中调用渲染器撤下几何的子区间。时间字段以纳秒计，`epoch_ms` 可与同一次运行的 `game.jfr` 对齐。`summary.json` 分别汇总全部帧、执行捕获批次的帧和开始移动后的帧。采样从场景目录就绪且有效视距达到 32 后开始。每个工作批次记录派发和收回的帧号，回归检查二者恰好相差一帧，并报告收回时的等待分位数。

## Virtual section 离线导出

实时客户端在内存中构建 64³ 虚拟 section。局部更新只捕获脏槽，并复用已发布的其余网格。显式导出会将网格写入 `output/virtual-sections/<存档目录名>/`。

在项目根目录运行以下命令可只读导出 26.3 存档目录内的主世界地形，历史版本的列在内存中经 Minecraft DataFixer 转换。

```powershell
.\gradlew.bat runClient "-PexportSave=run/saves/采葛LLYSH终"
.\gradlew.bat runClient "-PexportSave=run/saves/GNLXC_main_v1.0.1"
```

导出器在独立游戏目录加载模型，使用 Realtime PT、软件 alpha（OMM 关闭）和客户端的树叶、生物群系混合设置。缺失列只向邻域采样提供空气与默认生物群系。输出保留包含非空气方块的全部批次，包括没有可见面的实心 section。每个新文件回读后逐槽核对。导出成功后 `sections.tsv` 列出本次有效批次的 X、Y、Z 和十六进制非空槽掩码，槽号为 `x + 4*z + 16*y`。同目录的 `catalog.bin` 是构建这些网格的模型目录。

导出后可运行 `cargo run --locked --release -p terrain --example mesh_audit -- "output/virtual-sections/采葛LLYSH终"` 检查实际打包的网格。工具接收一个或多个导出目录。参见[检查口径、五个存档的结果和待修项](crates/terrain/MESH_AUDIT.md)。

## 从导出地形离屏渲染

`app` 直接读取导出的网格，使用游戏的 Realtime PT 管线、方块颜色图集和 MERS 预设。运行时需要支持 Vulkan 光线追踪的显卡。导出完成后场景目录中会出现 `scene.bin`，其中记录静态图集和每个区块的指纹。旧导出可重跑上节命令补齐。相机只绘制静态地形，动画纹理固定到首帧。

```powershell
cargo run --release -p app -- "output/virtual-sections/采葛LLYSH终" --width 3840 --height 2160 --ms 500 --eye 1508,362,501 --target 1542,205,426 --radius 380 --fov 56 --output output/renders/caige-4k-500ms.png
```

`--eye` 和 `--target` 使用世界方块坐标，省略时从非空区块自动取景。`--radius` 限制目标点周围载入的水平范围，单位为方块。`--ms` 是预热后用于累积完整样本的墙钟预算，以 GPU 围栏确认完成。至少渲染 1 spp，因此极短预算可能被一个样本超过。线性浮点均值在读回前一次转换为 sRGB。命令同时输出实际 spp、累积耗时与包含缓存读取、建场、预热和 PNG 编码的总耗时。

游戏内 **DLSS 光线重建** 默认为 **自动**。**DLSS 模式** 选择重建的输入分辨率，默认 **性能**，DLAA 使用原分辨率。可用 `/pt dlss_rr off` 关闭，用 `/pt dlss_rr auto` 恢复自动选择。离屏工具使用 `--dlss-rr`。RR 输入和反照率导引使用线性 BT.2020。首表面样本求均值后再将颜色钳制到非负 FP16 范围。RR 重建、泛光和测光沿用此色域，显示和 EXR 读回转回线性 BT.709。运动验收可以使用 `--dlss-rr --strafe 6 --yaw 3`。构建前按相邻引擎的 `crates/streamline/README.md` 安装已锁定的 NVIDIA SDK。

视频设置 **曝光补偿** 或命令 `/pt exposure_ev -1.25` 在自动曝光之后全局调整显示亮度。范围 −4 至 +4 EV，步长 0.05 EV，默认 0。每提高 1 EV 曝光倍率翻倍。实时、DLSS RR 和游戏内离线快照即时生效，保留曝光适应与累积历史。用 `/pt exposure_ev` 查询当前值。配置直接保存 EV 值。

视频设置 **色相恢复** 调整色相恢复比例，范围 0–100%，默认 50%；**饱和度调整** 调整 HSV 饱和倍率的增量，范围 −100% 至 +100%，默认 0%，−100% 为灰度，+100% 将饱和度加倍并限制在全饱和以内。两项在实时 PT、DLSS RR 和离线快照中即时生效，保留曝光适应和渲染历史。离屏工具沿用引擎默认值。

视频设置 **观测纬度** 调整观测纬度（北为正，−90–90°，默认 30°）；**太阳黄经** 调整季节（0° 春分、90° 夏至、180° 秋分、270° 冬至，按北半球命名，默认 0°）。太阳轨迹沿用引擎 `atmosphere::SolarOrbit`，按 Minecraft 的 Overworld 时钟作为当地视太阳时：0 tick 为 6:00，6000 tick 为正午。方向遵循 Minecraft 的东 +X、上 +Y、南 +Z，保留地平线以下的太阳方向及极昼／极夜。不从现实日期推算季节，不改变服务器时钟；无天空维度不启用太阳。修改后逐帧生效。Vanilla RT 保留原版光照。

**泛光** 默认开启，离线快照忽略此项。采用旧项目同一宽带圆孔 Airy 近似：5×5 近场残差和九层二项式远翼，所有有效线性 HDR 像素参加能量守恒的滤波；画外为黑色，越界光量随裁切丢失。滤镜位于 RR 重建后、自动测光与 Prime DRT 前，工作图按尺寸复用，不反馈到 PT／RR 历史。PNG 包含该效果，EXR 保留滤镜前的线性 HDR。离屏工具同样默认开启，可用 `--no-bloom` 关闭；太阳可直接指定 `--sun`，或用 `--solar-ticks 6000 --solar-latitude 30 --solar-longitude 90` 生成夏至正午方向。离屏工具沿用自己的参数，不读取游戏配置。

**大气透视** 默认开启，在 Guide 后、PT 前沿主视线随机采样一个空气点，并光追判断太阳遮挡，形成淡的视距雾和体积光。复用四波段大气与完整多重散射，遮挡时同时关闭直接和多重散射源项、仅保留消光，避免洞穴漏光。覆盖首个表面前最多 1024 m 的空气段；天空只修正被遮挡的近场散射，避免重复叠雾。RR 复用 Guide 的真实首交距离；水下相机跳过空气雾。离屏用 `--no-view-fog` 关闭。该效果属于光照，PNG 与线性 EXR 均会包含；泛光仍仅作用于显示输出。

加上 `--dlss-rr --strafe 1 --yaw 4` 可渲染运动相机。起点沿终点相机右轴偏移 1 格，并绕世界 Y 轴偏航 4°，最后一帧精确落在指定机位。运动序列需要 RR，普通累积只接受静态机位。游戏根据当前相机所在流体选择初始介质，离屏水下机位使用 `--underwater`。每个离屏序列在预热结束后显式重置历史。`--frames 32` 可替代时间预算，以 32 个等距机位复现同一路径。`--sample-group` 指定正的二次幂 Sobol 组长。旧配置的 0 映射为组长 1，每帧更换扰乱种子。Realtime PT 默认使用组长 256，从第 2 次反弹起执行平方根俄罗斯轮盘赌。`--seed` 和 `--roulette-start` 控制扰乱种子和起赌深度。

渲染会话在成功提交后推进 `FrameHistory`。静态离线渲染在原生分辨率累积，实时原生渲染输出本帧结果。运动时的历史重建由 RR 管理。世界替换、场景身份域替换、渲染域变化或显式请求会重置历史。

### 静态 VCM 与独立相机探测

`vcm` 是离屏 `app` 的可选 Cargo feature，游戏默认构建不启用。每轮全帧共用单波长，发射 524288 条光路，每条保留 4 个顶点槽，默认半径为 1 像素，沿用引擎的渐进收缩与 256 跳安全上限。仅支持静态相机，保留大气背景和太阳，关闭视距雾、RR 和重投影。

```powershell
cargo build --release -p app --features vcm
target/release/app.exe "output/virtual-sections/采葛LLYSH终" --vcm --vcm-photons 524288 --vcm-probes 16384 --eye 1508,362,501 --target 1542,205,426 --radius 380 --fov 56 --width 640 --height 360 --frames 64 --output output/vcm.exr
```

`--vcm-probes` 默认为 0，使用相机中心的截断柯西太阳提议和相机位置查灯树。正值要求是 16 的倍数且不超过发射条数。每轮先追踪独立的稀疏相机路径，沿 BSDF 和介质传播，在可连接散射点中均匀保留一个。每个探测点占 16 字节，结果仅在 GPU 上保留一轮。

太阳按光路编号从 16 个探测点的小组中采样。75% 的概率均匀选一个投影圆盘，25% 沿用原提议，失效点退回原提议。发射密度合并相邻小组的全部重叠圆盘，每块最多 256 个探测点，降低落在单个小组覆盖范围外的光子权重。每次遍历探测数组独立分块，尾块按各组实际分配的光路数加权。探测覆盖半径取探测距离的 5%，最小半格，与合并半径独立。

局部灯在单个目标点查灯树，保留每盏灯的非零选择概率，方向等权混合余弦分布与目标圆锥。相机端用配对光路编号恢复同一条件下的发射密度，光子合并沿用各自光路的 MIS 前缀。镜面链末端命中太阳时，保留更早的连续顶点产生的连接和合并竞争项。纯镜面相机路径的太阳命中仍取完整权重。

加 `--vcm-stats` 可将线性 EXR 的 R、G 分别改为每条相机路径通过几何与 BSDF 检查的太阳、局部灯合并次数，B 为至少合并一次的相机路径比例。计数包含直接照明，不能单独衡量焦散质量。

`python scripts/bench_vcm_probes.py` 使用 NumPy 和 OpenEXR，对两份导出的四个机位运行 16 spp 合并统计、三个种子的 64 spp 和 2 秒对照。可用 `--views cavern lava` 选择机位。参考取两种提议各自独立种子的 512 spp 线性均值。结果写入 `output/vcm-camera-guiding/results.csv`，`--analyze-only` 可从已有输出重算。线性 RMSE 保留极亮样本，对数亮度误差以参考图平均亮度归一化后计算 `log1p(max(Y, 0) / mean(Y_ref))` 的 RMSE。低频功率与引擎 `render_analysis` 一样排除直流，仅计入半径不超过 1/32 cycles/pixel 的频带。

#### 水晶群焦散对照

`--vcm-caustics` 只输出从光源出发、经至少一次离散散射且中间无连续散射、最后与相机路径合并的贡献。保留原有 VCM 通量、MIS 权重和相机路径吞吐。搭配 `--vcm-stats` 时只计入这些光子。该层不包含顶点连接、相机直接命中以及先漫反射再经玻璃的贡献，策略权重也可能随提议变化。

`python -B scripts/bench_vcm_crystals.py` 在导出的采葛地形上测试三个水晶投影近景。分辨率 640×360，竖直视场角 48°，加载半径 168 格。两个机位沿用默认太阳方向，另一个采用较高的太阳仰角。可传 `--views 01 20 02` 选择机位。脚本先计时完整画面，再按同种子、同帧数重放焦散层。参考图取两种提议各 512 spp 的平均，焦散占比为两层参考图的平均亮度之比。另以三个种子的逐像素 RGB 样本方差的全图均值开平方，衡量不依赖参考图的波动。结果见 `output/crystal-vcm/results.csv`。

## Nsight Graphics 抓帧

在项目根目录用 PowerShell 7 运行准备脚本。它默认构建带 Slang 源码调试信息的 `nsight` 档位，并输出 Nsight 的三个启动字段。

```powershell
.\scripts\prepare-nsight.ps1 -Offline
```

在 Nsight Graphics 的 **GPU Trace Profiler** 启动设置中，将 `target/nsight-launch` 下的 `application.txt`、`directory.txt` 和 `arguments.txt` 分别填入 **Application Executable**、**Working Directory** 和 **Command Line Arguments**，然后启动。若出现进程选择，选择 Minecraft 客户端的 `java.exe`。进入世界并选好渲染器后抓帧。

启动命令将准备好的 DLL 打包到开发客户端加载的模组 JAR。`launch.json` 记录 DLL 的路径、档位和 SHA-256。首次下载依赖时可省略 `-Offline`，复用已有 DLL 时可加 `-SkipBuild`。要抓取其他构建档位可指定 `-Profile release` 或 `-Profile debug`。

## 表面解码特化

Realtime PT 在构建时分别编译实时着色、离屏累积和 RR 光学导引的 closest-hit SPIR-V。Realtime PT 和 Vanilla RT 在各自的 closest-hit 中调用 `voxel_surface` 的 `Surface.decode` 读取纹素，各自定义命中载荷和着色流程。普通模型面、合并地形、粒子和骨骼各有自己的采样路径。地形底图和可选贴层分别记录可达的加权选择、multipart 随机数、像素对齐矩形和任意四角 UV。纹理坐标、权重和颜色存放在表面属性中。

载入资源目录时收集并去重解码键，每个键对应当前管线中的一个 hit group。三个 SPIR-V 特化常量指定纹理来源、底图 UV 能力和可选贴层的 UV 能力。Realtime PT 的 closest-hit 用第四个常量裁剪 MERS 读取、法线和发光解码。raygen 根据命中载荷计算 BSDF、灯光树采样与 MIS。区块只为批次中出现的键构建几何，动态模型在模板安装时绑定记录，帧内直接通过 SBT 选择 closest-hit。重载后键集合相同则复用管线。发布包包含所需的 SPIR-V，运行时无需 Slang 编译器。

## Opacity micromap

视频设置里的 **不透明度微贴图**（OMM）默认为 **自动**。宿主在创建 Vulkan 设备时协商 `VK_EXT_opacity_micromap` 及其 `micromap` 特性；支持时 Realtime PT 和 Vanilla RT 可以使用 OMM，选择 **关** 则使用软件 alpha 判定。离线回放使用相同选择，命令行参数为 `--omm auto` 和 `--omm off`。

发布构建预编译两种渲染器的 OMM、SER 开关组合。any-hit 按 OMM 选择，miss 和 closest-hit 由各组合共享。进入世界或切换选项时，模组按当前设置创建管线，并烘焙本资源代的纹理覆盖模板与模型 BLAS。新加载或被编辑的区块沿用现有的分帧建网和 BLAS 发布流程。

像素对齐的双面静态镂空可以使用二值 OMM。全单面的虚拟 section 启用实例硬件裁背。单双面混合时，单面的 OMM 跳过透明区域，已覆盖候选由 any-hit 检查绕序，两侧各自保留模型提供的 UV。可重复的合并叶面按当前纹理方向覆盖为边长 1、2、4 方块的正方形，共享两三角形模板。动画纹理按所有有效帧的 alpha 阈值结果烘焙四态 OMM，亚像素 UV 则按微三角可能触及的纹素范围烘焙。只有不能由模板确定覆盖的区域需要在命中时读取纹理 alpha。透明混合、动态粒子、实体皮肤及复合贴层沿用各渲染器的材质判定。

## Shader Execution Reordering

视频设置 **着色器执行重排**（SER）默认为 **自动**。当设备支持 `VK_EXT_ray_tracing_invocation_reorder`、启用对应特性，并且驱动报告 `REORDER` 时，Realtime PT 和 Vanilla RT 会在遍历结束、调用材质着色器之前请求重排。Realtime PT 的阴影射线只判断可见性，沿用普通追踪。选择 **关** 可单独关闭 SER，场景就绪日志会列出 OMM 与 SER 的实际状态。离线回放支持 `--ser auto` 和 `--ser off`。

## 实时捕获边界

- Java 按 Rust 请求转发原版方块及生物群系的调色板和压缩存储字。资源换代时转发模型、状态属性、遮挡形状、生物群系颜色目录与采样参数。Rust 依据 Minecraft 26.3 的原版规则选择群系、计算颜色和面遮挡。
- 区块管理器持有每批的 section 网格、着色属性和 BLAS。局部修改只捕获受影响的 section，重建所属批次的 BLAS。发布时从待生效的覆盖集合构建 TLAS，复用其余 BLAS。内部及一圈邻域共 6×6×6 个 section 必须同时就绪。MC 26.3 的 FULL 列提供维度高度内的全部 section，因此捕获前检查 36 列；缺列时挂起请求，直到加载通知补齐再捕获。已知空气和高度范围外按空处理。
- 视频设置 **每帧建网请求上限** 控制每帧可请求的虚拟区段数量，默认 8，范围 1–64。诊断时用 `/pt mesh_paused on` 暂停新请求，已提交的任务仍会完成。暂停期间新地形可能不可见。用 `/pt mesh_paused off` 恢复当前预算。切换世界或重置设置也会解除暂停。一个 virtual section 约含 4×4×4 个 Minecraft section。6×6 列全部 FULL 后，同一请求的脏槽共享一份带边界的压缩邻域。缺列的请求挂起等待通知。帧 N 完成规划和原始捕获，在绘制前把整批派给 Rayon，并行解码、建网和准备材质。帧 N+1 可以先规划并捕获新请求，绘制前才等待上一批、验证编辑或移动撤销的票据、录制上传并发布。每次至多一批在途。额度耗尽仍发布已完成的覆盖并清退域外区块。调节预算即时生效。
- 资源换代时捕获整个方块状态目录，预计算确定性模型分支。地形更新时将所有静态方块和流体的可见面烘焙进所在 4×4×4 section 批次的 BLAS，同时写入 UV、裁切标志和生物群系乘色。每个非空虚拟 section 对应一个 BLAS 和一个静态 TLAS 实例。内部按材质解码键排列 geometry，射线用实例 SBT 基址和 GeometryIndex 选择命中记录。所有可独立放置的无染色烘焙部件都在资源初始化时构建模板，支持下落实体。
- 生物基础模型复用原版姿态、皮肤和刚性部件，启用或资源换代时枚举基础部件、成年和幼年模型，预建整代模板 BLAS 并上传资源包 textures/entity 下的皮肤。Vulkan 渲染器独占模板和设备地址表。帧内按固定槽号借用，撤下旧 TLAS 并等待在途工作结束后才能释放旧代。下落方块复用完整未染色方块模板，单四边形粒子共享单位平面。当前覆盖基础外观，装备层、运行时下载皮肤和自定义粒子绘制尚待接入。粒子采用首命中 alpha 裁切。
- 静态覆盖的 Vulkan 实例和命中属性地址表常驻 GPU。动态帧上传当前姿态、着色参数以及展示物的可见网格，GPU 复制静态记录、生成动态实例并构建 TLAS。纯静态覆盖未变时只更新帧参数。光追着色器直接采样 Minecraft 的方块、粒子和物品图集。字形等独立纹理按更新版本缓存像素。两条管线都在 raygen 写入最终 RGBA8，并通过同一图形队列复制到游戏主颜色附件。宿主拥有 Vulkan 设备、队列、图集及颜色附件。复用提交资源仍需等待 fence。离线诊断命令回读数据以生成文件。
