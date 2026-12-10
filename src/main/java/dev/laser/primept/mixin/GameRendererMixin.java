package dev.laser.primept.mixin;

import dev.laser.primept.ClientSession;
import net.minecraft.client.renderer.GameRenderer;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

@Mixin(GameRenderer.class)
abstract class GameRendererMixin {
    @Inject(method = {"close", "setLevel"}, at = @At("HEAD"))
    private void primept$reset(CallbackInfo ci) {
        ClientSession.worldChanged();
    }

    @Inject(method = "renderItemInHand", at = @At("HEAD"), cancellable = true)
    private void primept$hideSnapshotHands(CallbackInfo ci) {
        if (ClientSession.hideSnapshotHands())
            ci.cancel();
    }
}
