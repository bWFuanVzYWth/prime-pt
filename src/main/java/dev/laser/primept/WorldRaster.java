package dev.laser.primept;

public interface WorldRaster {
    enum Mode { VANILLA, PRIME, RESTORING }

    /** 当前已生效的世界绘制状态。 */
    Mode primept$mode();

    /** 在提取边界完成切换。原版资源及捕获跟踪均恢复后才允许原版绘制。 */
    Mode primept$update(Runnable rebuildTracking);
}
