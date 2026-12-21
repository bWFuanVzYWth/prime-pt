package dev.laser.primept.mixin;

import dev.laser.primept.PtSettings;
import net.minecraft.client.Options;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Unique;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.ModifyArg;
import org.spongepowered.asm.mixin.injection.Slice;

@Mixin(Options.class)
abstract class OptionsMixin implements PtSettings.Owner {
    @Unique private final PtSettings primept$settings = new PtSettings();

    // 仅替换原版视距滑块的上界，沿用默认值、存档和服务器协商。模拟距离独立。
    @ModifyArg(method = "<init>",
               slice = @Slice(
                   from = @At(value = "CONSTANT", args = "stringValue=options.renderDistance"),
                   to = @At(value = "CONSTANT", args = "stringValue=options.simulationDistance")),
               at = @At(value = "INVOKE",
                        target = "Lnet/minecraft/client/OptionInstance$IntRange;<init>(IIZ)V"),
               index = 1, allow = 1)
    private static int
    primept$renderDistance(int original) {
        return PtSettings.MAX_RENDER_DISTANCE;
    }

    /** 视频设置界面关闭后仍供命令和逐帧渲染使用。 */
    @Override
    public PtSettings primept$settings() {
        return primept$settings;
    }
}
