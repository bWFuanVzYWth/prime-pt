package dev.laser.primept.mixin;

import net.minecraft.client.renderer.StagedVertexBuffer;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.gen.Invoker;

@Mixin(StagedVertexBuffer.Draw.class)
public interface WorldFeatureDrawAccess {
    @Invoker("freeVertexData") void primept$freeVertexData();
}
