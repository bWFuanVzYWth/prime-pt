# 光谱采样结构比较

在原 `prime_pt` 目录运行，不创建工作树。依赖 Slang 2026.20、Vulkan RT 驱动、`spirv-val`，报告脚本使用 NumPy、Matplotlib、OpenEXR、Pillow。

游戏与普通离屏渲染当前为 **PBRT SampleVisible、4 通道**，原生大气也是重拟合四节点。共享默认值定义在引擎
`crates/openpbr/shaders/spectrum_config.slangh`；下面的扫描仍显式覆盖策略和通道数用于复现实验。
2026-12-08 用户选择四通道实测；此前六通道折中与八节点大气的报告为历史结果，不能当作当前画质/耗时测量。
之后太空太阳源谱已统一为 D65，移除最终太阳白点适应；扫描脚本采用当前代码的白点约定。
历史报告和源码快照保存在 `output/spectral-v2-20261205`，不随默认值修改。
PBRT 实现、Radziszewski 等 2009 原始采样论文及 Wilkie 等 2014 HWSS 理论出处分别记录在
[引擎 color 数据说明](../../laser-engine/crates/color/data/README.md#可见光采样出处) 与
[OpenPBR HWSS 说明](../../laser-engine/crates/openpbr/README.md#hwss-共路径入口)。

```powershell
$env:SLANGC = 'C:/Users/linlin/AppData/Local/Programs/Slang/2026.20/bin/slangc.exe'
$env:PYTHONUTF8 = '1'
cargo build --release -p app
cargo build --release --manifest-path ../laser-engine/Cargo.toml -p render_analysis
python scripts/compile_spectral_sweep.py --out output/spectral-v2-20261205/shaders
python scripts/bench_spectral_sweep.py --out output/spectral-v2-20261205
python scripts/report_spectral_sweep.py --out output/spectral-v2-20261205
```

结果目录应当新建；断点续跑会核对应用、着色器和已保存图像的 SHA-256。不要在一轮测量中重编应用或覆盖着色器。GPU负载串行，耗时阶段不要并行运行其他GPU工作。

| `SPECTRAL_STRATEGY` | 结构 | 通道范围 |
| --- | --- | --- |
| 0 | Uniform完整XYZ | 3–9 |
| 1 | PBRT SampleVisible完整XYZ，游戏默认 | 3–9 |
| 2 | AP0完整三元组，共同相位、等数量分层 | 3/6/9 |
| 3 | XYZ-norm完整XYZ | 3–9 |
| 4 | 等权AP0混合CDF，完整XYZ | 3–9 |

XYZ-norm对应平坦光谱下独立单波长XYZ总方差目标，不能称为场景或Oklab全局最优。AP0混合方案采用混合PDF自身的逆CDF分层；它不是原RoboCute逐分量估计器。旧的不均衡4/5/7/8通道推广已删除，编译期拒绝不完整三元组。

固定相机与导出地形。等spp使用384×216、1/8/64 spp、四个独立种子；直接等预算使用同分辨率、50/200/1000 ms、四种子。完整样本不能拆分，实际耗时与spp必须一并阅读。单样本耗时在1280×720按三次128 spp独立测量。建场、预热、读回、文件编码均不计入累积时间；当前数字包含CPU提交及GPU围栏等待，不是纯GPU时间戳。

`quality/<variant>/<spp>-<seed>.exr` 与 `equal-time/<variant>/ms<budget>-<seed>.exr` 都是显示变换前的线性BT.709浮点EXR。报告预览才进行曝光、裁剪及sRGB编码。不能用截屏或PNG代替原始指标输入。

启动时生成2048×8 RGBA32F纹理：CIE/D65及逆CDF引导使用硬件线性插值；区间一次Load取出CDF/PDF端点，解析求逆并用同一PDF计权。上半区CDF存负尾积分，包含负零符号。不要把近似逆CDF的硬件插值结果直接当作最终波长，再搭配不一致的理论PDF。

```powershell
cargo test --release --manifest-path ../laser-engine/Cargo.toml -p voxel_pt --lib --features streamline
cargo test --release -p prime_renderer --test packet_sensor --test visible_wavelengths -- --ignored --test-threads=1
cargo test --manifest-path ../laser-engine/Cargo.toml -p laser_vulkan --test shader_tables -- --ignored --test-threads=1
```

指标复用引擎 `render_analysis oklab` 与 `oklab-noise`。等预算σab直接来自重复实验的逐像素K−1样本方差，不能通过异分辨率的误差和耗时乘积替代。所有路径保留64跳安全兜底。

## 优化后的 PBRT 通道复测

环境求值移至 miss 后，变体必须同时编译并替换 raygen 与 miss，保证通道数、采样策略一致。
`compile_spectral_sweep.py` 为每个配置生成两份 SPIR-V，`app --spectral-miss` 配套加载；
命中载荷与几何仍共用生产实现。旧的只替换 raygen 的通道扫描不能直接用于新架构。

```powershell
cargo build --locked --release -p app
python scripts/compile_spectral_sweep.py --out C:/repositories/prime_pt/output/spectral-channels-1080p-20261207/shaders --strategies pbrt --channels 3 4 5 6 7 8 --reference-strategies uniform pbrt
python scripts/bench_spectral_channels.py --out output/spectral-channels-1080p-20261207 --width 1920 --height 1080
python scripts/report_spectral_channels.py --out output/spectral-channels-1080p-20261207
```

主测 1920×1080、原 dark/open 两视角、PBRT 3–8 通道，50/200/1000 ms 软预算，8 个独立种子。
另外测三次 128 spp 耗时及 PBRT6 前后漂移。参考是两份独立 Uniform8 8192 spp 的均值，
有效 16384 spp；PBRT8 2048 spp 用于跨策略残差检查。参考残噪单列，不将候选高 spp 残差等同于偏差。
所有图像保持同分辨率、原始线性 BT.709 FP32 EXR；不启用 RR、Guide、视距雾或显示泛光。
本次考察 PT 波长包，不将结果外推到整个游戏帧或 RR 后的观感。

候选每 dispatch 为 1 spp，参考每 dispatch 批量32个独立样本。GPU任务串行，独立预热、
读回与编码不计入预算；CPU提交与围栏等待计入。记录真实时长及整样本数，不缩放误差来模拟等时间。
输出 `report.html`、`metrics.csv`、`summary.csv`、`analysis.json`，原始图像位于各视角的
`equal-time/pbrt-N/ms<budget>-<seed>.exr`。结果目录的二进制/着色器签名不匹配时拒绝续跑。
