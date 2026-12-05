package dev.laser.primept;

import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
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

    /** 色相向曲线处理前的色相恢复的比例，范围 0..100%。 */
    public final OptionInstance<Integer> hue;
    /** HSV 饱和倍率的增量，范围 -100..50%，-100% 为灰度。 */
    public final OptionInstance<Integer> saturation;
    /** 快速圆孔泛光开关；在 RR 重建后、测光与 DRT 前处理线性 HDR。 */
    public final OptionInstance<Boolean> bloom;
    /** 主视线段随机太阳可见性及大气输运，默认开启。 */
    public final OptionInstance<Boolean> viewFog;

    /** 读取已保存的补偿；无配置时色相为 50%，饱和度为 0%。 */
    public DisplaySettings() {
        hue = option("Prime DRT Hue Compensation", "prime-pt-drt-hue.txt", 0, 100, 50, "%",
                     "Restore the hue before tone mapping. 0% disables hue compensation.");
        saturation = option("Prime DRT Saturation Compensation", "prime-pt-drt-saturation.txt",
                            -100, 50, 0, "%",
                            "Adjust saturation after tone mapping. -100% is grayscale; 0% adds "
                                + "no saturation boost.");
        bloom = toggle("Prime Circular Bloom", "prime-pt-circular-bloom.txt");
        viewFog = toggle("Prime Aerial Perspective", "prime-pt-view-fog.txt");
    }

    private static OptionInstance<Boolean> toggle(String name, String filename) {
        Path path = FabricLoader.getInstance().getConfigDir().resolve(filename);
        boolean enabled = true;
        try {
            if (Files.isRegularFile(path))
                enabled = !Files.readString(path).trim().equalsIgnoreCase("false");
        } catch (IOException error) {
            org.slf4j.LoggerFactory.getLogger("prime_pt").warn("Cannot read {}", name, error);
        }
        return new OptionInstance<>(name, OptionInstance.noTooltip(),
                                    (caption, value)
                                        -> Component.literal(value ? "On" : "Off"),
                                    new OptionInstance.Enum<>(java.util.List.of(true, false),
                                                              com.mojang.serialization.Codec.BOOL),
                                    enabled, value -> {
                                        try {
                                            Files.writeString(path, value.toString());
                                        } catch (IOException error) {
                                            org.slf4j.LoggerFactory.getLogger("prime_pt")
                                                .warn("Cannot save {}", name, error);
                                        }
                                    });
    }

    static OptionInstance<Integer> option(String name, String filename, int min, int max,
                                          int fallback, String unit, String tooltip) {
        Path path = FabricLoader.getInstance().getConfigDir().resolve(filename);
        int initial = fallback;
        try {
            if (Files.isRegularFile(path))
                initial = Math.clamp(Integer.parseInt(Files.readString(path).trim()), min, max);
        } catch (IOException | NumberFormatException error) {
            org.slf4j.LoggerFactory.getLogger("prime_pt").warn("Cannot read {}", name, error);
        }
        return new OptionInstance<>(
            name, OptionInstance.cachedConstantTooltip(Component.literal(tooltip)),
            (caption, value)
                -> caption.copy().append(": " + value + unit),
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
