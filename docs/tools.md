# Prime PT 测试、离屏渲染与性能分析

[玩家说明和构建步骤](../README.md) · [代码结构与渲染流程](rendering.md)

以下命令均从模组根目录（`gradlew.bat` 所在目录）运行。先按[构建说明](../README.md#从源码构建)准备相邻引擎、编译器和 SDK。文中的存档名称、机位和输出路径是示例，请替换为本机数据。

| 目标 | 工具 |
| --- | --- |
| 验证安装包和实际游戏行为 | [Fabric 测试客户端](#fabric-测试客户端) |
| 区分捕获、建网、上传和等待的开销 | [合成基准](#区块上传卡顿基准)和[真实存档回归](#真实存档回归) |
| 固定几何、机位和采样条件 | [导出地形](#virtual-section-离线导出)后[离屏渲染](#从导出地形离屏渲染) |
| 研究光子合并和焦散 | [静态 VCM](#静态-vcm-与独立相机探测) |
| 分析游戏内 GPU 时间 | [Nsight Graphics 抓帧](#nsight-graphics-抓帧) |

## Fabric 测试客户端

`build` 默认打包 release DLL，`-PnativeProfile=debug` 保留调试信息。Rust 与 Slang 均使用 O3，release 额外启用 Rust fat LTO 并剥离符号及着色器调试信息。模组直接借用宿主 Vulkan 设备。独立离屏工具通过 `prime_renderer/offscreen` 创建设备。

```powershell
.\gradlew.bat build publish
.\gradlew.bat runClient
```

`publish` 可选，将同一 JAR 和 Maven 元数据写入本地 `build/repository`，坐标为 `dev.laser:prime-pt:0.1.0`。`runClient` 已配置游戏参数 `--graphicsBackend VULKAN` 和 JVM 参数 `--enable-native-access=ALL-UNNAMED`。

`runClient` 从发布 JAR 加载模组并进入主菜单。测试环境的设置、日志和存档保存在本目录的 `run` 下。可以在游戏中创建存档，或将包含 `level.dat` 的存档目录复制到 `run/saves`。已有测试存档时可直接进入世界。

VS Code 工作区关闭 Java 自动编译，由 Gradle 的 `build` / `runClient` 统一生成 class，避免 IDE 与 Gradle 同时写入 `build/classes/java/main`。`jar` 会核对包内 Mixin 配置对应的类。缺失时在构建阶段报错，不能将不完整的 JAR 交给客户端。

```powershell
.\gradlew.bat runClient "-Pworld=Shader Test"
```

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

### 真实存档回归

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

导出后可运行 `cargo run --locked --release -p terrain --example mesh_audit -- "output/virtual-sections/采葛LLYSH终"` 检查实际打包的网格。工具接收一个或多个导出目录。参见[检查口径、五个存档的结果和待修项](../crates/terrain/MESH_AUDIT.md)。

旧版 frame.bin 读取器和命令见历史提交 2a3eef6。当前回放使用本节的 section 导出与离屏 app。

## 从导出地形离屏渲染

[app](../crates/app/src/main.rs) 直接读取导出的网格，使用游戏的 Realtime PT 管线、方块颜色图集和 MERS 预设。运行时需要支持 Vulkan 光线追踪的显卡。导出完成后场景目录中会出现 `scene.bin`，其中记录静态图集和每个区块的指纹。旧导出可重跑上节命令补齐。相机只绘制静态地形，动画纹理固定到首帧。

```powershell
cargo run --release -p app -- "output/virtual-sections/采葛LLYSH终" --width 3840 --height 2160 --ms 500 --eye 1508,362,501 --target 1542,205,426 --radius 380 --fov 56 --output output/renders/caige-4k-500ms.png
```

`--eye` 和 `--target` 使用世界方块坐标，省略时从非空区块自动取景。`--radius` 限制目标点周围载入的水平范围，单位为方块。`--ms` 是预热后用于累积完整样本的时间预算，以 GPU 围栏确认完成。至少渲染 1 spp，因此极短预算可能被一个样本超过。输出 PNG 时，线性浮点均值在读回前转换为 sRGB。选择 `--output output/scene.exr` 可以保留线性 HDR。命令同时输出实际 spp、累积耗时与包含缓存读取、建场、预热和 PNG 编码的总耗时。

离屏工具使用独立参数，不读取游戏配置。可用 `cargo run --locked --release -p app -- --help` 查看默认构建的选项。`--dlss-rr` 启用性能档光线重建，`--specular-chain` 启用常规离屏 PT 的镜面链采样。当前命令行工具中这两个开关互斥，游戏内可以同时启用。离屏 PT 用 `--bounces`（1–256） 指定上限，默认 64，启用 `--dlss-rr` 时默认 16。离屏工具不提供实时首表面路径分裂。

- `--no-seamless-glass` 保留玻璃逐纹素颜色和边框，`--no-bloom` 关闭泛光，`--no-view-fog` 关闭大气透视。
- `--sun X,Y,Z` 指定太阳方向，或用 `--solar-ticks 6000 --solar-latitude 30 --solar-longitude 90` 生成夏至正午方向。
- [常规离屏 PT](../crates/renderer/src/offscreen.rs) 关闭不透明度微贴图（OMM），请求启用着色器执行重排（SER）。以启动日志 `Ray tracing features` 为准。

加上 `--dlss-rr --strafe 1 --yaw 4` 可渲染运动相机。起点沿终点相机右轴偏移 1 格，并绕世界 Y 轴偏航 4°，最后一帧精确落在指定机位。运动序列需要 RR，普通累积只接受静态机位。游戏根据当前相机所在流体选择初始介质，离屏水下机位使用 `--underwater`。每个离屏序列在预热结束后显式重置历史。`--frames 32` 可替代时间预算，以 32 个等距机位复现同一路径。

省略 `--sample-group` 时，静态 PT 和 VCM 的相机路径逐像素渐进，RR 使用组长 1 按帧扰乱。显式指定正的二次幂可对照旧版的像素分组，0 仍等效于 1。VCM 的共享波长、探测和发射不受这个覆盖项影响。Rust 的 `SequenceOptions.sample_group` 相应改成 `Option<u32>`，缺省用 `None`，指定组长用 `Some(n)`。Realtime PT 从第 2 次反弹起执行平方根俄罗斯轮盘赌。`--seed` 和 `--roulette-start` 控制扰乱种子和起赌深度。

比较两种采样策略时，可以用 `--batch-ms 250,500 --batch-seeds 1,2,3 --batch-warmup 32 --output output/baseline` 复用场景和管线，预热后分别按两个时间预算、三个种子渲染。等样本数对照可把 `--batch-ms 250,500` 换成 `--batch-spp 16,32`。批处理把 `--output` 解释为目录，每组输出一份 EXR。比较不同策略时请使用不同目录。批处理不能和 `--dlss-rr` 或 `--frames` 组合。

### 静态 VCM 与独立相机探测

游戏构建包含[实验性 VCM](rendering.md#实验性离线-vcm)，离屏 `app` 需打开 `vcm` feature。两者默认开启相机探测与色散。游戏按 `vcm_paths` 上限选择二次幂档位，离屏默认使用设备允许的最大路径数，`--vcm-photons` 仍可指定精确条数。下面的命令显式指定小预算，便于与旧版对照。离屏 `--bounces` 默认 256，`--no-dispersion` 可关闭 VCM 色散。

```powershell
cargo build --release -p app --features vcm
target/release/app.exe "output/virtual-sections/采葛LLYSH终" --vcm --vcm-photons 524288 --vcm-probes 16384 --eye 1508,362,501 --target 1542,205,426 --radius 380 --fov 56 --width 640 --height 360 --frames 64 --output output/vcm.exr
```

`cargo run --locked --release -p app --features vcm -- --help` 可查看这一构建额外提供的选项。

省略 `--vcm-photons` 时按设备预算最大化光路数，显式指定时至少 256 条，超限会报错。省略 `--vcm-probes` 时每 32 条光路配一条探测，向上补齐到 16 的倍数。指定 0 会关闭探测，使用相机中心的截断柯西太阳提议和相机位置查灯树。正值要求是 16 的倍数且不超过发射条数。每轮先追踪独立的稀疏相机路径，沿 BSDF 和介质传播，在可连接散射点中均匀保留一个。每个探测点占 16 字节，结果仅在 GPU 上保留一轮。

太阳按光路编号从 16 个探测点的小组中采样。75% 的概率均匀选一个投影圆盘，25% 沿用原提议，失效点退回原提议。发射密度合并相邻小组的全部重叠圆盘，每块最多 256 个探测点，降低落在单个小组覆盖范围外的光子权重。每次遍历探测数组独立分块，尾块按各组实际分配的光路数加权。探测覆盖半径取探测距离的 5%，最小半格，与合并半径独立。

局部灯在单个目标点查灯树，保留每盏灯的非零选择概率，方向等权混合余弦分布与目标圆锥。相机端用配对光路编号恢复同一条件下的发射密度，光子合并沿用各自光路的 MIS 前缀。镜面链末端命中太阳时，保留更早的连续顶点产生的连接和合并竞争项。纯镜面相机路径的太阳命中仍取完整权重。

离屏 VCM 可加 `--vcm-layered`。相机按四个波长层并行追踪，随后在 GPU 逐像素归并一次，光源路径预算和色散模型不变。与 `--vcm-single-wave` 互斥。每像素额外需要 16 字节，合并计数诊断需要 32 字节，规划光源路径预算时已计入。游戏默认调度保持不变。

加 `--vcm-profile` 逐轮输出 `vcm_gpu_ms`，三列分别为发射、RTNN 构建和相机阶段（含分层归并）的 GPU 毫秒数。预热、相机探测、显示及主机等待不在三列之内。比较性能时同时指定光路数和探测数，否则容量变化会影响工作量。地形导出 v6 记录紧贴灯面的整格玻璃。旧快照可回放，但不含这列，检查此类焦散须重新导出。

加 `--vcm-stats` 可将线性 EXR 的 R、G 分别改为每条相机路径通过几何与 BSDF 检查的太阳、局部灯合并次数，B 为至少合并一次的相机路径比例。计数包含直接照明，不能单独衡量焦散质量。

`python scripts/bench_vcm_probes.py` 使用 NumPy 和 OpenEXR，对两份导出的四个机位运行 16 spp 合并统计、三个种子的 64 spp 和 2 秒对照。可用 `--views cavern lava` 选择机位。参考取两种提议各自独立种子的 512 spp 线性均值。结果写入 `output/vcm-camera-guiding/results.csv`，`--analyze-only` 可从已有输出重算。线性 RMSE 保留极亮样本，对数亮度误差以参考图平均亮度归一化后计算 `log1p(max(Y, 0) / mean(Y_ref))` 的 RMSE。低频功率与引擎 `render_analysis` 一样排除直流，仅计入半径不超过 1/32 cycles/pixel 的频带。

#### 默认预算与相机引导复测

压紧前的历史数据来自 RTX 4090，`scripts/bench_vcm_probes.py` 的 street 机位，640×360，默认太阳，关闭泛光与视距雾，开启色散。下表用 `--vcm-stats --frames 16` 输出未曝光的线性 EXR。蓝通道全图均值表示每条相机路径至少合并一次的比例，包含直接光。时间只计累积。

| 每轮光路 | 探测数 | 命中率 | 毫秒/轮 |
| ---: | ---: | ---: | ---: |
| 524,288 | 0 | 2.19% | 14.55 |
| 524,288 | 16,384 | 7.68% | 15.72 |
| 7,450,073 | 0 | 19.51% | 119.12 |
| 7,450,073 | 232,816 | 33.84% | 123.00 |

同一机位关闭计数，使用 `--batch-ms 4000 --batch-seeds 39133,981241,433853`。两档均开启默认比例的探测。小预算得到 252–254 spp，最大预算得到 31–32 spp。逐通道计算三个种子的样本方差，再取全图均值的平方根，线性 RGB 从 0.249 降至 0.147。亮度 Y 从 0.0945 到 0.0944，按各档平均亮度归一化的 `log1p(max(Y, 0) / mean(Y))` 从 0.120 升至 0.147。这组数据只说明同机位的短时波动，未测量对无偏参考的误差。光子数增加后每轮有更多合并机会，但固定时间内用于相机和共享波长的轮数更少。

#### 波长、镜面链和高亮诊断

VCM 默认每轮全帧共享一个波长，保留色散，下一轮重新采样。离屏工具用 `--specular-chain` 开启阳光镜面链，游戏沿用镜面链开关。`--vcm-single-wave` 显式选择默认值。`--vcm-four-wave` 用四个波长串行对照，`--vcm-layered` 直接选择四层并行。两种对照都将总光路预算分给四层。`--no-dispersion` 独立控制是否固定折射率。轮数按亚像素样本计数，四波长模式每轮每像素追踪四条相机路径，合并次数和命中率按四路取平均。

`--vcm-term` 可单独输出一项线性 EXR。同一相机、种子和固定轮数下，`environment`（环境与叠加）、`emitter`（直接命中灯面）、`lamp`、`sun`、`connection`、`sun-merge`、`lamp-merge`、`chain` 八项之和应与整图一致，允许浮点累积差异。太阳合并又可拆为 `sun-first`（首落点）、`sun-caustic`（此前全是离散事件）、`sun-indirect`（此前至少一次连续事件）。后三项只用于拆解 `sun-merge`。分项保留竞争权重，计时用完整渲染。

```powershell
python -B scripts/bench_vcm_spectral.py --views fiber street sun
python -B scripts/bench_vcm_spectral.py --analyze-only
```

脚本需要 numpy、OpenEXR 和对应地形导出，默认目录依次为 `vcm-room`、`GNLXC_main_v1.0.1`、`光影测试`。支持 `--cache`、`--paths`、`--ms` 和 `--out`。复现设置及数据见[四波长 VCM 实测](vcm-spectral.md)。

运行 `python -B scripts/bench_vcm_budget.py --cases one4k` 可生成光导和街景的单波长 4K 参考图，扫描每轮光路预算并输出等时 RMSE 和彩噪。加 `--analyze-only` 可复用已有结果。见[4K 单波长等时测试](vcm-spectral.md#4k-单波长等时测试)。

#### 固定工作量下的 VCM 优化

RTX 4090，7,450,073 条光路、232,816 条探测，默认色散，关闭泛光和视距雾。预热后 32 轮普通辐射输出，时间单位 ms，取算术平均。房间两版均包含灯面介质修正。街景使用相同旧快照。整轮取累积墙钟时间除以轮数，包含三列以外的工作。

| 场景 | 阶段 | 发射 | RTNN | 相机 | 整轮 |
|---|---|---:|---:|---:|---:|
| Shader Test 854×480 | 优化前 | 84.59 | 31.77 | 35.11 | 152.23 |
| Shader Test 854×480 | 优化后 | 24.04 | 31.22 | 14.65 | 70.65 |
| GNLXC street 640×360 | 优化前 | 80.78 | 32.42 | 8.40 | 123.34 |
| GNLXC street 640×360 | 优化后 | 32.15 | 32.41 | 5.11 | 70.80 |

同种子同工作量，线性 RGB 平均绝对差分别为 9.35e-11 和 4.90e-7，最大绝对差为 5.51e-7 和 0.0864。此对照检查优化漂移，不衡量估计器对真值的偏差。房间使用 `--eye 23.375,82.85616,56.631 --target 23.3751,72.85616,56.631 --radius 100 --fov 70 --sun 0,-1,0`。同机离屏工具默认上限为 8,938,537 条光路、279,344 条探测，房间 83.99 ms/轮，RTNN 占 37.15 ms。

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
