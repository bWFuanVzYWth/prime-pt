package dev.laser.primept.benchmixin;

import dev.laser.primept.DynamicCapture;
import dev.laser.primept.DynamicModelChecks;
import net.minecraft.client.Camera;
import net.minecraft.client.renderer.state.level.*;
import org.spongepowered.asm.mixin.*;
import org.spongepowered.asm.mixin.injection.*;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

@Mixin(DynamicCapture.class)
abstract class DynamicModels {
    @Unique private boolean modelsChecked;
    @Inject(method = "extract", at = @At("RETURN"))
    private void verifyModels(Camera camera, float ticks, ParticlesRenderState particles,
                              CameraRenderState cameraState, PlayerRenderState playerState,
                              boolean viewHands, CallbackInfo ci)
        throws ReflectiveOperationException {
        if (!modelsChecked) {
            try {
                DynamicModelChecks.verify((DynamicCapture)(Object)this, cameraState, playerState);
                modelsChecked = true;
            } catch (Throwable failure) {
                net.minecraft.client.Minecraft.getInstance().stop();
                throw failure;
            }
        }
    }
}
