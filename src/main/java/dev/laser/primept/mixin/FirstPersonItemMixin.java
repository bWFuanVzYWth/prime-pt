package dev.laser.primept.mixin;

import com.mojang.blaze3d.vertex.PoseStack;
import dev.laser.primept.ClientSession;
import net.minecraft.client.renderer.SubmitNodeStorage;
import net.minecraft.client.renderer.item.ItemStackRenderState;
import net.minecraft.client.resources.model.geometry.ItemQuads;
import net.minecraft.world.item.ItemDisplayContext;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.*;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

@Mixin(SubmitNodeStorage.class)
abstract class FirstPersonItemMixin {
    @Inject(method = "submitItem", at = @At("HEAD"), cancellable = true)
    private void primePhysicalItem(PoseStack pose, ItemDisplayContext context, int light,
                                   int overlay, int outline, int[] tints, ItemQuads quads,
                                   ItemStackRenderState.FoilType foil, CallbackInfo ci) {
        if (ClientSession.capturedFirstPersonItem(context, quads))
            ci.cancel();
    }
}
