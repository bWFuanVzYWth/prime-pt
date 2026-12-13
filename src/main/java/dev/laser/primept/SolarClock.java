package dev.laser.primept;

/** 由客户端设置持有的太阳时钟缓存。当天的轨迹由引擎 SolarOrbit 计算。 */
final class SolarClock {
    // 仅缓存小型客户端时钟，不保留 ClientLevel；换世界时替换，逐帧不查注册表或时钟哈希表。
    private net.minecraft.client.ClientClockManager clockManager;
    private net.minecraft.client.ClientClockManager.ClientClockInstance clock;
    /**
     * 按宿主时钟的暂停、速率和小数 tick 插值，返回当天的当地太阳 tick。
     * 客户端线程调用；时钟管理器只在世界切换后重新解析。
     */
    double ticks(net.minecraft.client.multiplayer.ClientLevel level, float phase) {
        var manager = level.clockManager();
        if (clockManager != manager) {
            var holder = level.registryAccess()
                             .get(net.minecraft.world.clock.WorldClocks.OVERWORLD)
                             .orElseThrow();
            clock = manager.getInstance(holder);
            clockManager = manager;
        }
        return Math.floorMod(clock.totalTicks(), 24000L) + clock.partialTick() +
            (clock.isPaused() ? 0.0 : phase * clock.rate());
    }
}
