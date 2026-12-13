package dev.laser.primept.mixin;

import dev.laser.primept.PtSettings;
import net.minecraft.client.Options;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Unique;

@Mixin(Options.class)
abstract class OptionsMixin implements PtSettings.Owner {
    @Unique private final PtSettings primept$settings = new PtSettings();

    /** 视频设置界面关闭后仍供命令和逐帧渲染使用。 */
    @Override
    public PtSettings primept$settings() {
        return primept$settings;
    }
}
