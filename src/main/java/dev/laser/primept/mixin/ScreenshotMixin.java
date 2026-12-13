package dev.laser.primept.mixin;

import com.mojang.blaze3d.pipeline.RenderTarget;
import dev.laser.primept.ClientSession;
import java.io.File;
import java.util.function.Consumer;
import net.minecraft.client.Screenshot;
import net.minecraft.network.chat.Component;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Redirect;

@Mixin(Screenshot.class)
abstract class ScreenshotMixin {
    // 只配对截图键的普通截图。原版继续负责 PNG 的 GPU 读回、异步编码和聊天反馈。
    @Redirect(method = "grab(Lnet/minecraft/client/Minecraft;Z)V",
              at = @At(value = "INVOKE",
                       target = "Lnet/minecraft/client/Screenshot;grab(Ljava/io/File;Lcom/mojang/"
                                + "blaze3d/pipeline/RenderTarget;Ljava/util/function/Consumer;)V"))
    private static void
    primept$capture(File game, RenderTarget target, Consumer<Component> feedback) {
        String png = ClientSession.captureHdr(game.toPath().resolve(Screenshot.SCREENSHOT_DIR));
        if (png == null)
            Screenshot.grab(game, target, feedback);
        else
            Screenshot.grab(game, png, target, 1, feedback);
    }
}
