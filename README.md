# Prime PT 首命中回放

将 laser-engine 与 prime_pt 放在同一父目录。Cargo 从 `../laser-engine` 加载本地引擎依赖。

Rust workspace 中，`crates/minecraft` 是 Minecraft 的原生接口及回放入口，`crates/prime_pt` 的 App 持有每次开启期间的渲染器、宿主设备借用、地形及捕获计划，`crates/terrain` 实现静态方块模型、流体、颜色、section 捕获规划与网格发布数据，`crates/instances` 构建下落方块、粒子和生物部件的模板目录并持有皮肤，按三段独立的变换流发布实例，`crates/renderer` 负责引擎适配、回放输出与实时显示后处理，`crates/pre_trace` 提供首命中光追程序和参数布局。Fabric 客户端使用 Gradle 默认目录 `src/main/java` 和 `src/main/resources`。

从 Prime PT 项目根目录运行以下命令，将路径替换为已有的 Prime PT 捕获目录。需要支持 Vulkan ray tracing pipeline 的设备和 Slang 编译器。

```powershell
cargo run -- "C:/path/to/capture" --validate
```

默认按捕获相机的宽高比输出到 `target/prime-pt`，宽度为 320 像素。可用 `--width` 和 `--output` 覆盖。每个 region 对应一个 TLAS 实例，局部 quad 拆为 012 和 023。相机与太阳可见性共用 any-hit 的正面和 alpha 覆盖判定。

输出目录中的 `first-hit.png` 显示首命中底层图集的 RGB。其余 PNG 分别显示实例、材质、atlas UV、几何法线和太阳可见性。`hit.rgba32fle` 从左上角逐行保存四个小端 float32，依次为实例序号、材质 ID、实例内三角形序号和命中距离，miss 的距离为零。

## Fabric 发布包和游戏内测试

在 Windows x86-64 上从本目录运行。构建需要 JDK 25、Rust 工具链和 Slang。Gradle Wrapper 会编译 Rust release DLL 并放进模组 JAR。

```powershell
.\gradlew.bat build publish
.\gradlew.bat runClient
```

`build/libs/prime-pt-0.1.0.jar` 可直接放入 Minecraft 26.3 客户端实例的 `mods` 目录。使用 Fabric Loader 0.19.5、Java 25 和 Vulkan 图形后端，可在启动器 JVM 参数中加上 `--enable-native-access=ALL-UNNAMED`。`publish` 将同一 JAR 和 Maven 元数据发布到本地 `build/repository`，坐标为 `dev.laser:prime-pt:0.1.0`。

`runClient` 从发布 JAR 加载模组并进入主菜单。测试环境的设置、日志和存档保存在本目录的 `run` 下。可以在游戏中创建存档，或将包含 `level.dat` 的存档目录复制到 `run/saves`。已有测试存档时可直接进入世界。

```powershell
.\gradlew.bat runClient "-Pworld=Shader Test"
```

视频设置中的 **Prime PT First Hit** 默认关闭，选择保存在 `config/prime-pt-first-hit.txt`。开启后以玩家的三维位置规划多个 4×4×4 section 批次。三个轴都按世界网格对齐，垂直范围裁剪到当前维度。当前实时几何使用 LOD0。关闭后恢复原版画面。

## 实时捕获边界

- Java 转发区块和设置变化，按 Rust 请求的 section 捕获一格邻域、方块状态、烘焙模型分支与权重、遮挡形状、流体属性和未混合的生物群系颜色。模型模板与遮挡规则按资源版本分配标识并复用。当前支持原版静态地形规则。
- 区块管理器持有每批的 section 网格、着色属性和 BLAS。局部修改只捕获受影响的 section，重建所属批次的 BLAS。发布时从待生效的覆盖集合构建 TLAS，复用其余 BLAS。内部及一圈邻域共 6×6×6 个 section 必须同时就绪。MC 26.3 的 FULL 列提供维度高度内的全部 section，因此捕获前检查 36 列；缺列时挂起请求，直到加载通知补齐再捕获。已知空气和高度范围外按空处理。
- 规划一次处理所有可推进的协调工作。每个 quad 上传 4 个 float3 顶点、UV 和一个 RGB8/cutout 字，按 012、023 共享索引；每次规划最多发起 1 个批次构建、发布 8 个覆盖变化。客户端线程取得 FULL 邻域，同步并行捕获独立 section，Rust 再并行建网。两个阶段分别使用会话持有的线程池，并行度取自运行时可用处理器数。每帧按其他工作耗时和最近一轮捕获、建网耗时调整任务数，整批齐备后建立 BLAS 并发布。期间再次变化的槽位回到待捕获集合。
- 资源换代时捕获整个方块状态目录，预计算确定性模型分支。地形更新时将所有静态方块和流体的可见面烘焙进所在 4×4×4 section 批次的 BLAS，同时写入 UV、裁切标志和生物群系乘色。每个有可见面的批次占用一个静态 TLAS 实例。所有可独立放置的无染色烘焙部件都在资源初始化时构建模板，支持下落实体。
- 生物基础模型复用原版姿态、皮肤和刚性部件，启用或资源换代时枚举基础部件、成年和幼年模型，预建整代模板 BLAS 并上传资源包 textures/entity 下的皮肤。Vulkan 渲染器独占模板和设备地址表。帧内按固定槽号借用，撤下旧 TLAS 并等待在途工作结束后才能释放旧代。下落方块复用完整未染色方块模板，单四边形粒子共享单位平面。当前覆盖基础外观，装备层、运行时下载皮肤和自定义粒子绘制尚待接入。粒子采用首命中 alpha 裁切。
- 静态覆盖的 Vulkan 实例和命中属性地址表常驻 GPU。动态帧只上传当前姿态和着色参数，GPU 复制静态记录、生成动态实例并构建 TLAS。纯静态覆盖未变时只更新相机。光追着色器直接采样 Minecraft 的方块、粒子和物品图集，显示着色器在 GPU 上转换颜色，再通过同一图形队列复制到游戏主颜色附件。宿主拥有 Vulkan 设备、队列、图集及颜色附件。实时路径没有像素回读，复用提交资源仍需等待 fence。离线诊断命令回读数据以生成文件。
