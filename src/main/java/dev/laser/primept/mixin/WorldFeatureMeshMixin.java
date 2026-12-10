package dev.laser.primept.mixin;

import com.mojang.blaze3d.vertex.MeshData;
import dev.laser.primept.WorldFeatures;
import java.util.List;
import net.minecraft.client.renderer.StagedVertexBuffer;
import net.minecraft.client.renderer.feature.FeatureRenderDispatcher;
import org.spongepowered.asm.mixin.Final;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Shadow;
import org.spongepowered.asm.mixin.injection.*;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

@Mixin(StagedVertexBuffer.Draw.class)
abstract class WorldFeatureMeshMixin {
    @Inject(method = "append", at = @At("HEAD"))
    private void primept$mesh(MeshData data, CallbackInfo ci) {
        WorldFeatures.mesh((StagedVertexBuffer.Draw)(Object)this, data);
    }
}

@Mixin(StagedVertexBuffer.class)
abstract class WorldFeaturePagesMixin implements WorldFeatures.Pages {
    @Shadow @Final private List<StagedVertexBuffer.Draw> draws;
    @Shadow
    private void finishLastVertexBuilder() {
        throw new AssertionError();
    }
    @Override
    public void primept$finish() {
        finishLastVertexBuilder();
    }
    @Override
    public void primept$drain() {
        primept$finish();
        for (var draw : draws)
            ((WorldFeatureDrawAccess)draw).primept$freeVertexData();
    }
}

@Mixin(FeatureRenderDispatcher.class)
abstract class WorldFeatureUploadMixin {
    @Redirect(method = "prepareFrameWithContext",
              at = @At(value = "INVOKE",
                       target = "Lnet/minecraft/client/renderer/StagedVertexBuffer;upload()V"))
    private void
    primept$upload(StagedVertexBuffer staged) {
        if (WorldFeatures.active())
            ((WorldFeatures.Pages)staged).primept$drain();
        else
            staged.upload();
    }
}
