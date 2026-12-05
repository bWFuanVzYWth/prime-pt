package dev.laser.primept;

import net.minecraft.client.OptionInstance;

/** Options 拥有的观测点与季节；方向计算由引擎 SolarOrbit 负责，游戏只提供当地太阳时。 */
public final class SolarSettings {
    // 仅缓存小型客户端时钟，不保留 ClientLevel；换世界时替换，逐帧不查注册表或时钟哈希表。
    private net.minecraft.client.ClientClockManager clockManager;
    private net.minecraft.client.ClientClockManager.ClientClockInstance clock;
    /** 观测纬度，北为正，范围 -90..90°。 */
    public final OptionInstance<Integer> latitude;
    /** 太阳黄经，0/90/180/270° 对应北半球春分／夏至／秋分／冬至。 */
    public final OptionInstance<Integer> longitude;

    /** 沿用旧项目北纬 30°、春分的默认轨迹，季节由用户明确设置。 */
    public SolarSettings() {
        latitude = DisplaySettings.option(
            "Prime Solar Latitude", "prime-pt-solar-latitude.txt", -90, 90, 30, "°",
            "Observer latitude. Positive values are north of the equator.");
        longitude = DisplaySettings.option(
            "Prime Solar Ecliptic Longitude", "prime-pt-solar-longitude.txt", 0, 359, 0, "°",
            "Season: 0 spring equinox, 90 summer solstice, 180 autumn equinox, 270 winter "
                + "solstice (northern hemisphere).");
    }

    /**
     * 按宿主时钟的暂停、速率和小数 tick 插值，返回当天的当地太阳 tick。
     * 客户端线程调用；时钟管理器只在世界切换后重新解析。
     */
    public double ticks(net.minecraft.client.multiplayer.ClientLevel level, float phase) {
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
