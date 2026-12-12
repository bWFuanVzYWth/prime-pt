# PBRT 四通道可见波长采样试验

引擎与 Prime 分别在原目录 `C:/repositories/laser-engine`、`C:/repositories/prime_pt` 开发，分支均为 `feat/hwss4-visible`，从封存的四通道基线建立。八通道源码提交保留在两仓库的 `feat/hwss8-spectral`，测试包也保留。

采样移植自本地 PBRT-v4 提交 `5f7a606`：`src/pbrt/util/spectrum.h` 的 `SampledWavelengths::SampleVisible`，以及 `src/pbrt/util/sampling.h` 的逆 CDF 和 PDF。引擎 `color/shaders/visible_wavelengths.slang` 提供无资源四通道采样核。四个通道在 CDF 空间循环移位；波长密度集中在视觉敏感区域，保留 360..830 nm 全范围。

初始吞吐和方向路径密度比例仍为 1/4。最终 CIE 积分逐通道除以波长 PDF，替代原均匀采样的 470；该 PDF 不计入方向路径后验，避免重复补偿。PDF 在传感器阶段重算，不增加跨追踪常驻状态。

非色散共享几何、两个顺序灯族、能量表、原生大气四谱节点和固定太空太阳白点保持原有约定。64 跳硬上限仍是必须保留的安全兜底。

本次用于手动比较 RR 暗光彩噪与帧率，不运行画质／性能指标套件。功能验证覆盖 GPU 波长/PDF 与 PBRT 独立参考、波长积分归一化，以及实际传感器的常量谱、D65 和太阳谱积分。

2026-12-05：用户实测确认这一版彩噪可以接受，因此迁回原目录继续开发，移除临时工作树。后续复用原目录环境和缓存，不再自行新建工作树。

2026-12-05：GPU 采样／传感器集成测试、太阳白点单元测试及全部 5 项大气集成回归通过。GPU 测试对照 65,536 个四通道包，并单独覆盖逆 CDF 下端点；积分使用中点网格，不把左矩形有限分辨率误差误判为采样偏差。静态 raygen 保持 20 个循环，没有八通道矩阵展开。

Release 原生库、应用和测试 JAR 构建通过。测试包位于 `C:/repositories/prime_pt/output/hwss4-visible/prime-pt-0.1.0-hwss4-visible.jar`，`build.json` 记录源码文件和二进制哈希，嵌入 DLL 与独立 DLL 已逐字节哈希核对。RR 两帧冒烟已出图；原有 NGX 内部图像两条 WRITE_AFTER_WRITE 同步验证告警仍存在，未视为验证全部通过。
