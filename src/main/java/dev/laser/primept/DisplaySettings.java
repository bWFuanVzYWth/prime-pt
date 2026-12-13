package dev.laser.primept;

import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Locale;
import java.util.function.IntFunction;
import net.fabricmc.loader.api.FabricLoader;
import net.minecraft.client.OptionInstance;
import net.minecraft.network.chat.Component;

/** 由 Minecraft Options 独占、客户端线程读写的显示设置；逐帧复制数值给原生渲染器。 */
public final class DisplaySettings {
    /** Options mixin 提供其拥有的设置，不引入全局可变设置实例。 */
    public interface Owner {
        /** 返回随 Options 生命周期保留的显示设置。 */
        DisplaySettings primept$displaySettings();
        /** 返回同一 Options 拥有的太阳轨迹设置。 */
        SolarSettings primept$solarSettings();
    }

    static final int STEPS_PER_EV = 20;
    /** 测光后施加的全局补偿，滑条和配置文件均以 0.05 EV 为一档。 */
    public final OptionInstance<Integer> exposure;
    /** 色相向曲线处理前的色相恢复的比例，范围 0..100%。 */
    public final OptionInstance<Integer> hue;
    /** HSV 饱和倍率的增量，范围 -100..100%，-100% 为灰度。 */
    public final OptionInstance<Integer> saturation;
    /** 快速圆孔泛光开关；在 RR 重建后、测光与 DRT 前处理线性 HDR。 */
    public final OptionInstance<Boolean> bloom;
    /** 主视线段随机太阳可见性及大气输运，默认开启。 */
    public final OptionInstance<Boolean> viewFog;

    /** 读取已保存的补偿；无配置时色相为 50%，饱和度为 0%。 */
    public DisplaySettings() {
        exposure =
            option("exposure", "prime-pt-exposure-steps.txt", -4 * STEPS_PER_EV, 4 * STEPS_PER_EV,
                   0, steps -> String.format(Locale.ROOT, "%+.2f EV", toEv(steps)));
        hue = option("hue", "prime-pt-drt-hue.txt", 0, 100, 50, "%");
        saturation = option("saturation", "prime-pt-drt-saturation.txt", -100, 100, 0, "%");
        bloom = toggle("bloom", "prime-pt-circular-bloom.txt");
        viewFog = toggle("view_fog", "prime-pt-view-fog.txt");
    }

    private static float toEv(int steps) {
        return (float)steps / STEPS_PER_EV;
    }

    /** 返回自动曝光适应之后应用的补偿，单位为 EV。 */
    public float exposureEv() {
        return toEv(exposure.get());
    }

    private static OptionInstance<Boolean> toggle(String key, String filename) {
        String name = "primept.settings." + key;
        Path path = FabricLoader.getInstance().getConfigDir().resolve(filename);
        boolean enabled = true;
        try {
            if (Files.isRegularFile(path))
                enabled = !Files.readString(path).trim().equalsIgnoreCase("false");
        } catch (IOException error) {
            org.slf4j.LoggerFactory.getLogger("prime_pt").warn("Cannot read {}", name, error);
        }
        return OptionInstance.createBoolean(
            name, OptionInstance.cachedConstantTooltip(Component.translatable(name + ".tooltip")),
            enabled, value -> {
                try {
                    Files.writeString(path, value.toString());
                } catch (IOException error) {
                    org.slf4j.LoggerFactory.getLogger("prime_pt")
                        .warn("Cannot save {}", name, error);
                }
            });
    }

    static OptionInstance<Integer> option(String key, String filename, int min, int max,
                                          int fallback, String unit) {
        return option(key, filename, min, max, fallback, value -> value + unit);
    }

    private static OptionInstance<Integer> option(String key, String filename, int min, int max,
                                                  int fallback, IntFunction<String> format) {
        String name = "primept.settings." + key;
        Path path = FabricLoader.getInstance().getConfigDir().resolve(filename);
        int initial = fallback;
        try {
            if (Files.isRegularFile(path))
                initial = Math.clamp(Integer.parseInt(Files.readString(path).trim()), min, max);
        } catch (IOException | NumberFormatException error) {
            org.slf4j.LoggerFactory.getLogger("prime_pt").warn("Cannot read {}", name, error);
        }
        return new OptionInstance<>(
            name, OptionInstance.cachedConstantTooltip(Component.translatable(name + ".tooltip")),
            (caption, value)
                -> Component.translatable("options.generic_value", caption, format.apply(value)),
            new OptionInstance.IntRange(min, max), initial, value -> {
                try {
                    Files.writeString(path, value.toString());
                } catch (IOException error) {
                    org.slf4j.LoggerFactory.getLogger("prime_pt")
                        .warn("Cannot save {}", name, error);
                }
            });
    }
}
