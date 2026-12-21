# Prime PT

Prime PT 是 Minecraft Java 版的客户端模组，用路径追踪实时计算光在方块之间的传播。

把一盏灯放在红墙旁，附近的白墙也会染上一点红。阳光穿过彩色玻璃，会在地板上留下色块。同样的染色玻璃，薄薄一片能透过更多光，叠上几层颜色就会变深。模组自带原版材质预设，装好就能用原版纹理看这些效果。

平时可以边走边玩。想拍一张干净的照片时，可以固定画面，等画面里的噪点慢慢减少，再按一次 F2，同时保存普通截图和方便后期调色的 HDR 原图。

[下载安装](#下载安装) · [第一次进游戏](#第一次进游戏) · [调整画面和性能](#调整画面和性能) · [拍照](#拍照) · [常见问题](#常见问题) · [从源码构建](#从源码构建) · [全部设置和命令](#全部设置和命令)

## 下载安装

### 先确认能否运行

| 项目 | 当前版本的要求 |
| --- | --- |
| 系统 | Windows x64。发布包内含这个平台的原生程序 |
| 游戏 | Minecraft **Java 版 26.3**，Java 25 或更高版本 |
| 模组加载器 | Fabric Loader **0.19.5 或更高版本** |
| 路径追踪 | 游戏使用 Vulkan 图形后端，显卡和驱动支持 Vulkan 硬件光线追踪 |
| 可选加速 | 支持 NVIDIA DLSS 光线重建（RR）时默认自动启用。不可用时仍可用原分辨率路径追踪，画面通常会有更多噪点 |

开发中用 RTX 4090 和 616.56 驱动做过游戏内测试。其他显卡和驱动的兼容性还需要更多反馈。

**目前优先支持主世界。** 下界和末地的天空、雾和光照，部分装备、皮肤和特殊效果仍有缺口。雨雪、着火、失明等提示可能与原版不同。模组会保留你选择的渲染模式，跨维度时也一样。需要原版画面时可以在游戏里[关闭光追](#第一次进游戏)。

### 安装到客户端

1. 打开 [Prime PT 发布页](https://github.com/bWFuanVzYWth/prime-pt/releases)，选择适用于 Minecraft **26.3** 的版本。展开 **Assets**，下载以 `.jar` 结尾的文件，例如 `prime-pt-0.1.1.jar`。`Source code` 是源码压缩包。如果还没有发布 JAR，可以按下文[自己构建](#从源码构建)。
2. 在启动器里为 **26.3** 创建一个 Fabric 实例。实例指启动器中的一套游戏配置。使用官方启动器时，可用 [Fabric 安装器](https://fabricmc.net/use/installer/)，选择客户端、游戏版本和 Loader 版本，安装后在启动器中选中刚创建的 Fabric 配置。建议首次只装 Prime PT，方便排查问题。
3. 先启动一次这个实例，到主菜单后退出。在启动器中打开它的**游戏目录**。如果用官方启动器且没改过目录，按 `Win + R`，输入 `%APPDATA%\.minecraft` 后回车。开启了版本隔离时，请从启动器打开对应实例的目录。
4. 找到 `mods` 文件夹，没有就新建一个。把下载的 **JAR 原样放进去**，更新时移走旧版本。无需解压、双击或另外复制 DLL。当前包已包含所需的 Fabric 资源加载模块。单独使用 Prime PT 时无需额外安装 Fabric API。也可以对照 [Fabric 的模组安装说明](https://docs.fabricmc.net/players/installing-mods) 检查目录。
5. 用同一个 Fabric 实例重新启动游戏。若启动器允许选择图形后端，请选 **Vulkan**。如果进游戏后仍显示原版画面，按下面的步骤确认原因。

## 第一次进游戏

进入主世界，打开 **选项 → 视频设置 → Prime PT · 渲染**。默认已经打开**路径追踪**，**DLSS 光线重建**设为**自动**。附近地形需要一点时间陆续出现。

按 `T` 打开聊天栏，输入 `/pt status` 并回车。看返回消息中的大写模式名，就知道当前实际运行的是什么。

| 看到的字样 | 当前画面 |
| --- | --- |
| `REALTIME_RR` | 实时路径追踪，DLSS 光线重建已生效 |
| `REALTIME_PT` | 实时路径追踪，按原分辨率绘制 |
| `OFFLINE` | 正在累积一张固定画面，选回**实时**即可继续看世界变化 |
| `VANILLA_RT` | 保留原版光照，用光线追踪判断能看见哪些表面 |
| `VANILLA reason=…` | 原版画面。后面的原因见[常见问题](#常见问题) |

- **要恢复原版画面**，请在同一栏里同时关闭**路径追踪**和**光追可见性**。也可以依次输入 `/pt path_tracing off` 和 `/pt ray_traced_visibility off`。
- **要恢复模组默认值**，点**重置所有 Prime PT 设置**并确认，或输入 `/pt reset`。重置会重新打开路径追踪，原版视频设置保持不变。

## 调整画面和性能

拍远景时，在原版**视频设置**里把**渲染距离**调到需要的范围，最高 **120 区块**。单人世界的加载范围会跟随调整，模拟距离保持独立。多人游戏仍受服务器发送范围限制，可用 `/pt status` 查看生效的 `view_distance`（单位为区块）。

从 32 调到 120 时，同样形状的覆盖面积约为原来的 14 倍。远景可能需要更长时间加载，也会占用更多内存和显存。建议逐步调高，等目标建筑和远景都显示完整后再切换到离线快照。

建议一次只改一项，回到同一位置看效果。表里的名称都能在视频设置的 Prime PT 各栏里找到。

| 想改善什么 | 先试这一项 | 有什么取舍 |
| --- | --- | --- |
| 站着不动也卡 | 在 `REALTIME_RR` 下把 **DLSS 模式**从默认的**性能**调到**超级性能**。没有 RR 时，试试缩小游戏窗口 | 需要追踪的像素更少，远处细节可能变软 |
| 只在进图、飞行或加载新区块时卡 | 把**每帧建网请求上限**从 8 调到 4 或 2 | 每帧处理的新地形少一些，远处地形出现得更慢 |
| 室内、玻璃很多的地方慢 | 把**实时反弹上限**从 16 降到 8 | 光能经过的表面变少，多层玻璃后面或靠反射照亮的角落可能变暗 |
| 镜头移动时高光、水面或玻璃不稳 | 打开**首表面路径分裂**，同时采样表面反光和进入材质的光 | 实时每像素从 1 条路径增加到 2 条，显卡开销增加 |
| 想减少玻璃投影里的亮点 | 保持**镜面链采样**开启 | 专门采样阳光经光滑玻璃反射、折射的路径，会多追踪一些光线 |
| 想保留玻璃纹理边框 | 关闭**无缝玻璃** | 默认整块玻璃和玻璃板都取正面纹理中心的颜色和透明度 |
| 整体太亮或太暗 | 调**曝光补偿**，先试 −0.5 或 +0.5 EV | 在自动测光的基础上调亮度，每增加 1 EV，曝光量翻倍 |

`/pt status` 中的 `trace` 是实际追踪的分辨率，`output` 是最终画面分辨率。只有光线重建生效时，**DLSS 模式**才影响输入分辨率。看到 `dlss_rr=unavailable` 表示当前设备或驱动未能启用重建。想在支持 RR 的显卡上优先保留细节，可以由**性能**改成**质量**或 **DLAA**。

## 拍照

路径追踪开启时，直接按 **F2** 就可以截图。想减少暗处的颗粒，可以先拍一张离线快照。

1. 等想拍的建筑都显示出来，选好角度，等画面亮度稳定。
2. 在视频设置中把**路径追踪模式**改为**离线快照**，或输入 `/pt mode offline`。相机、场景、日照、纹理和最后一次实时测光会固定下来，立即按窗口原分辨率逐帧累积。光线重建会暂时停用。离线 PT 和 VCM 沿用实时模式的泛光设置，累积中可用 `/pt bloom on` 或 `/pt bloom off` 切换，无需重新累积。
3. 等噪点减少，按需调整**曝光补偿**，再按 **F2**。调整窗口大小、离线反弹上限或无缝玻璃会重新累积。
4. 选回**实时**或输入 `/pt mode realtime`。**快照只固定画面，游戏仍可能在继续运行**，请留意周围的危险。

离线 PT 默认开启玻璃和水的色散。四个波长共享空气中的路径，进入介质时分开追踪。详见[离线 PT 的色散](docs/rendering.md#离线-pt-的色散)。

**实验性 VCM** 在视频设置中把**离线渲染器**从 PT 改为 VCM，或输入 `/pt offline_renderer vcm`。再用 `/pt mode offline` 冻结画面。快照期间可用 `/pt offline_renderer pt` 切回 PT，同一机位从头累积。渲染器偏好会保存，切换世界仍回到实时模式。

VCM 适合观察折射焦散，每轮全帧共享一个波长，默认启用色散。镜面链采样也适用于 VCM。用**VCM 每轮光路上限**或 `/pt vcm_paths 524288` 调整每轮发射量。默认取设备预算允许的最高档，可能额外占用数 GiB 显存。没有光线查询支持时沿用离线 PT，用 `/pt status` 查看。具体算法和限制见[离线渲染器说明](docs/rendering.md#实验性离线-vcm)。

打开这个实例的 `screenshots` 文件夹，同一张截图会有两个同名文件。

- **PNG** 是游戏正常保存的截图。只想发给朋友就用它。
- **EXR** 是供后期处理的线性 HDR 图像，保留亮部信息，不含游戏界面、曝光补偿、泛光和最终显示调色。实时开启 RR 时，保存的是重建后的结果。

## 常见问题

**没有 Prime PT 设置，也用不了 `/pt`。** 先检查启动的是不是装了模组的 Fabric 26.3 实例。确认该实例的 `mods` 里只有一份 Prime PT，文件后缀是 `.jar`。使用默认目录时，完整路径类似 `%APPDATA%\.minecraft\mods\prime-pt-0.1.1.jar`。

**能看到设置，`/pt status` 却显示 `VANILLA`。** 看 `reason=` 后面的单词。

| 原因 | 怎么处理 |
| --- | --- |
| `disabled` | 在视频设置中开启路径追踪 |
| `pending` | 进入世界，等附近地形出现后再查一次 |
| `requires_vulkan` | 切换到 Vulkan 后重启。支持自定义**游戏参数**的启动器可以加 `--graphicsBackend VULKAN`。别填进 JVM 参数栏 |
| `rt_unavailable` | 当前设备没有启用所需的光追能力。检查游戏用的是哪张显卡、显卡是否支持硬件光追，以及驱动版本 |
| `session_failed` | 本次渲染会话失败。保留 `logs/latest.log`，关闭再打开路径追踪重试。仍有问题时用只装 Prime PT 的实例复测 |

**日志提到 Java 原生访问。** 如果警告中提到 `enable-native-access`，可以在这个实例的 **JVM 参数**里追加 `--enable-native-access=ALL-UNNAMED`。保留已有参数，前面用空格隔开。

**新地形一直不出现。** 检查是否处在离线快照，或误开了**暂停新建网请求**。用 `/pt mode realtime` 和 `/pt mesh_paused off` 恢复。下次进入世界时两项也会自动恢复。

可以在 [Prime PT Issues](https://github.com/bWFuanVzYWth/prime-pt/issues) 反馈问题。请附上游戏与模组版本、显卡型号和驱动版本、其他模组或资源包、`/pt status` 的完整结果，以及能重复出现问题的步骤。启动失败时请附上这次启动的 `logs/latest.log` 中相关报错，分享前可先隐去个人路径和服务器地址。

## 从源码构建

**已有成品 JAR 的玩家可以跳过整节。** 构建就是把源码变成上面安装用的一个 JAR。下面以 Windows x64 为例，无需编程经验，也不用另外安装 Gradle。

### 第一步　把两个项目放在一起

分别打开 [Prime PT 模组源码](https://github.com/bWFuanVzYWth/prime-pt) 和 [Laser Engine 引擎源码](https://github.com/bWFuanVzYWth/laser-engine)，在两个页面上各点一次 **Code → Download ZIP**。如果要构建某个已发布版本，请先按发布说明在两个仓库中选好配套的版本，再下载。

在文件资源管理器里新建一个文件夹，例如 `C:\pt`。把两个压缩包分别解压到里面，将模组文件夹改名为 `prime-pt`，引擎文件夹改名为 `laser-engine`。模组会在上一级目录查找 `laser-engine`，所以两个文件夹要并排放置。打开文件夹，确认能直接找到以下文件。

```text
C:\pt\
  laser-engine\
    Cargo.toml
    crates\streamline\setup.ps1
  prime-pt\
    Cargo.toml
    gradlew.bat
    gradle\wrapper\gradle-wrapper.jar
```

### 第二步　安装工具

下面每项只需安装一次。首次安装和构建需要联网。

1. **Java 开发包**。从 [Temurin 下载页](https://adoptium.net/temurin/releases/?version=25) 选 **25、Windows、x64、JDK、MSI**。安装时启用添加到 `PATH` 和设置 `JAVA_HOME` 的选项。启动器自带的 Java 可能只有运行游戏的部分。
2. **C++ 工具**。在 [Visual Studio 下载页](https://visualstudio.microsoft.com/downloads/) 找到 **Build Tools for Visual Studio**。运行安装器，勾选[使用 C++ 的桌面开发](https://learn.microsoft.com/zh-cn/cpp/build/vscpp-step-0-installation)，保留 MSVC x64/x86 编译工具和 Windows SDK。
3. **Rust**。在 [rustup 官网](https://rustup.rs/) 下载 Windows x64 安装程序，运行后按提示选默认安装。下一步会为这个项目选择编译器版本。
4. **Vulkan SDK**。从 [LunarG 下载页](https://vulkan.lunarg.com/sdk/home#windows) 安装 Windows 版 SDK。构建会用到其中的 `spirv-opt.exe`。
5. **Slang 着色器编译器**。从 [Slang 发布页](https://github.com/shader-slang/slang/releases) 下载 Windows x86_64 的编译器压缩包。本项目已用 **2026.20** 验证，需要支持 EXT SER 的版本。完整解压，找到 `slangc.exe`，保留它旁边的所有文件。

### 第三步　检查工具和目录

打开 `C:\pt\prime-pt`，点击文件资源管理器上方的地址栏，输入 `powershell` 并回车。在弹出的窗口里逐行粘贴下面的命令，每行按一次回车。

```powershell
Test-Path .\gradlew.bat
Test-Path ..\laser-engine\crates\streamline\setup.ps1
java -version
javac -version
rustup --version
spirv-opt --version
```

前两行都应显示 `True`。接着应看到 Java 和 javac 的版本号以 25 开头，以及 rustup 和 SPIRV-Tools 的版本。如果某行提示找不到命令，先检查第二步对应工具，安装后关掉这个窗口，重新打开 PowerShell。

接着安装并选用已验证的 Rust nightly。这一步只为当前窗口指定版本，不会改变其他项目默认使用的 Rust 版本。

```powershell
rustup toolchain install nightly-2026-10-21-x86_64-pc-windows-msvc --profile minimal
$env:RUSTUP_TOOLCHAIN = "nightly-2026-10-21-x86_64-pc-windows-msvc"
rustc --version
```

应看到 `1.101.0-nightly`。

在文件资源管理器里找到刚解压的 `slangc.exe`，按住 Shift 并右键，选择**复制文件地址**或**复制为路径**。把下面第一行等号右边的示例换成你复制的完整路径，保留一对双引号。

```powershell
$env:SLANGC = "C:\pt\slang\bin\slangc.exe"
& $env:SLANGC -version
```

能看到 Slang 版本号后，**继续用同一个窗口**。`$env:` 开头的设置只在当前窗口生效。重新打开窗口后，需要再运行设置 `RUSTUP_TOOLCHAIN` 和 `SLANGC` 的两行。

### 第四步　准备光线重建组件

仍在 `prime-pt` 目录执行下面这行。它会运行相邻引擎自带的安装脚本，下载指定版本的 NVIDIA Streamline 和 DLSS 文件，校验文件内容和 DLL 签名。当前构建会把运行库一起打包，即使游戏内关闭了 DLSS，这一步也需要完成。

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File ..\laser-engine\crates\streamline\setup.ps1
```

脚本显示已校验的文件数和 SDK 目录后再继续。这条命令的执行策略只对本次启动的 PowerShell 进程生效。以后只有在更换 SDK 版本或清理引擎的 `target` 目录后才需要重新准备组件。

### 第五步　生成并安装模组

```powershell
.\gradlew.bat build
```

第一次会下载依赖、编译渲染器和着色器并运行检查，可能要等一段时间。等到出现 **BUILD SUCCESSFUL**，用下面这行打开输出目录。

```powershell
explorer.exe .\build\libs
```

本版本的成品是 **`prime-pt-0.1.1.jar`**。复制到游戏实例的 `mods` 文件夹，按[安装步骤](#安装到客户端)启动即可。想在独立的测试目录试跑，可执行 `.\gradlew.bat runClient`。它使用 `prime-pt\run` 下的设置和存档。

以后更新源码时，记得同时更新配套的引擎。打开 PowerShell，重新设置第三步中的两个 `$env:` 变量。若第四步的 SDK 版本有变动，先重跑安装脚本。最后再运行 `.\gradlew.bat build`。已有的依赖和编译结果会自动复用。

### 构建失败时

从输出中往上找第一处具体报错，最后的 `BUILD FAILED` 只表示构建没有完成。

| 看到的提示 | 优先检查 |
| --- | --- |
| 找不到 `gradlew.bat` 或 `laser-engine` | 回到第一步。最常见的是多套了一层解压目录，或 PowerShell 没开在 `prime-pt` 下 |
| `JAVA_HOME` 无效或缺少 Java 25 | `JAVA_HOME` 应指向 JDK 安装目录，里面应有 `bin\javac.exe`。用 `.\gradlew.bat --version` 看 Gradle 在用哪个 Java |
| 找不到 `link.exe` 或 C++ 编译器 | 打开 Visual Studio Installer，点**修改**，检查第二步的 C++ 工具和 Windows SDK |
| `portable_simd` 或 `stable release channel` | 在运行构建的同一个窗口里检查 `rustc --version` 是否包含 `nightly` |
| `slangc` 或 `spirv-opt` 找不到 | 复查 `$env:SLANGC`。也可把 `$env:SPIRV_OPT` 设为 SDK 内 `Bin\spirv-opt.exe` 的完整路径 |
| `Streamline SDK` 校验失败 | 回到第四步，检查下载和校验输出。只装 Vulkan SDK 还缺少这组文件 |
| 下载超时 | 检查网络和报错中下载失败的地址，连接恢复后重跑失败的步骤 |

## 全部设置和命令

输入 `/pt` 或 `/pt help` 查看帮助，按 Tab 补全。`/pt exposure_ev` 查询当前值，`/pt exposure_ev -1.25` 设置为 −1.25 EV。设置保存在实例目录的 `config/prime-pt.properties`，例如 `exposure_ev=-1.25`。`mode` 和 `mesh_paused` 只在当前世界会话中生效。

| 视频设置 | 接在 `/pt` 后的名称 | 默认值 | 可用值 |
| --- | --- | --- | --- |
| 路径追踪 | `path_tracing` | `on` | `on` / `off` |
| 光追可见性 | `ray_traced_visibility` | `off` | `on` / `off`，关闭路径追踪后生效 |
| 路径追踪模式 | `mode` | `realtime` | `realtime` / `offline` |
| 离线渲染器 | `offline_renderer` | `pt` | `pt` / `vcm`（实验性） |
| VCM 每轮光路上限 | `vcm_paths` | `8388608` | 256 到 8388608 的二次幂，受设备预算约束 |
| DLSS 光线重建 | `dlss_rr` | `auto` | `auto` / `off` |
| DLSS 模式 | `dlss_mode` | `performance` | `dlaa` / `quality` / `balanced` / `performance` / `ultra_performance` |
| 首表面路径分裂 | `primary_split` | `off` | `on` / `off`，仅实时 |
| 镜面链采样 | `specular_chain` | `on` | `on` / `off` |
| 实时反弹上限 | `realtime_bounces` | 16 | 1–256 |
| 离线反弹上限 | `offline_bounces` | 64 | 1–256 |
| 不透明度微贴图 | `omm` | `auto` | `auto` / `off` |
| 着色器执行重排 | `ser` | `auto` | `auto` / `off` |
| 每帧建网请求上限 | `mesh_budget` | 8 | 1–64 |
| 暂停新建网请求 | `mesh_paused` | `off` | `on` / `off`，只暂停新请求 |
| 观测纬度 | `latitude` | 30 | −90 到 90，北纬为正 |
| 太阳黄经 | `solar_longitude` | 0 | 0–359，北半球春分为 0，夏至为 90 |
| 大气透视 | `view_fog` | `on` | `on` / `off`，控制远景薄雾和体积光 |
| 无缝玻璃 | `seamless_glass` | `on` | `on` / `off` |
| 曝光补偿 | `exposure_ev` | 0 | −4 到 +4，步长 0.05 EV |
| 色相恢复 | `hue_recovery` | 50 | 0–100，越高越接近调色前的色相 |
| 饱和度调整 | `saturation_adjustment` | 0 | −100 到 +100，−100 为灰度 |
| 泛光 | `bloom` | `on` | `on` / `off`，影响实时画面、离线快照和 PNG，EXR 保留泛光前的图像 |

反弹上限按每条主路径发出的光线数计算。相机 → A 算 1 次，相机 → A → B 算 2 次。阴影光线另算。纬度、黄经和百分比输入整数，省略单位。改变太阳轨迹只影响画面，不改变服务器时间。

## 进一步阅读

- [代码结构与渲染流程](docs/rendering.md) 介绍游戏怎样把场景交给引擎，以及材质、光照和历史数据的处理。
- [测试、离屏渲染与性能分析](docs/tools.md) 收录测试存档、区块导出、独立渲染、基准和 Nsight 抓帧命令。
- [开发计划](TODO.md) 列出已知缺口和待验证场景。
