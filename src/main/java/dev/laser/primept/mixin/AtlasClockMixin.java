package dev.laser.primept.mixin;

import dev.laser.primept.AtlasClock;
import net.minecraft.client.renderer.texture.TextureAtlas;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Unique;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

@Mixin(TextureAtlas.class)
public abstract class AtlasClockMixin implements AtlasClock {
    @Unique private int primePtAnimationTicks;
    public int primePtTicks() {
        return primePtAnimationTicks;
    }
    @Inject(method = "upload", at = @At("RETURN"))
    private void primePtReset(CallbackInfo ci) {
        primePtAnimationTicks = 0;
    }
    @Inject(method = "cycleAnimationFrames", at = @At("RETURN"))
    private void primePtAdvance(CallbackInfo ci) {
        primePtAnimationTicks++;
    }
}
