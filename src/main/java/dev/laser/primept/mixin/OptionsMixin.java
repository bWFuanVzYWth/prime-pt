package dev.laser.primept.mixin;

import dev.laser.primept.DisplaySettings;
import net.minecraft.client.Options;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Unique;

@Mixin(Options.class)
abstract class OptionsMixin implements DisplaySettings.Owner {
    @Unique private final DisplaySettings primept$display = new DisplaySettings();

    /** 设置随 Options 持有，视频设置界面关闭后仍供逐帧参数读取。 */
    @Override
    public DisplaySettings primept$displaySettings() {
        return primept$display;
    }
}
