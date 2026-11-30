package dev.laser.primept.mixin;

import dev.laser.primept.DynamicCapture;
import net.minecraft.client.renderer.entity.EntityRenderer;
import net.minecraft.core.BlockPos;
import net.minecraft.world.entity.Entity;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;

@Mixin(EntityRenderer.class)
abstract class IntrinsicLightMixin {
    // 使用相同的 renderer 覆写链求其自身亮度，普通实体的环境方块光在基类处归零。
    @Inject(method = "getBlockLightLevel", at = @At("HEAD"), cancellable = true)
    private void primeIntrinsicLight(Entity entity, BlockPos position,
                                     CallbackInfoReturnable<Integer> result) {
        if (position instanceof DynamicCapture.IntrinsicLightPos)
            result.setReturnValue(entity.isOnFire() ? 15 : 0);
    }
}
