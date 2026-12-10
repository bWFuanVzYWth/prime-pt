package dev.laser.primept.mixin;

import dev.laser.primept.DisplaySettings;
import dev.laser.primept.RenderSettings;
import dev.laser.primept.SolarSettings;
import net.minecraft.client.Options;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Unique;

@Mixin(Options.class)
abstract class OptionsMixin implements DisplaySettings.Owner, RenderSettings.Owner {
    @Unique private final DisplaySettings primept$display = new DisplaySettings();
    @Unique private final RenderSettings primept$render = new RenderSettings();
    @Unique private final SolarSettings primept$solar = new SolarSettings();

    /** 设置随 Options 持有，视频设置界面关闭后仍供逐帧参数读取。 */
    @Override
    public DisplaySettings primept$displaySettings() {
        return primept$display;
    }
    /** 与显示设置由相同 Options 实例持有，避免全局可变观测点。 */
    @Override
    public SolarSettings primept$solarSettings() {
        return primept$solar;
    }

    @Override
    public RenderSettings primept$renderSettings() {
        return primept$render;
    }
}
