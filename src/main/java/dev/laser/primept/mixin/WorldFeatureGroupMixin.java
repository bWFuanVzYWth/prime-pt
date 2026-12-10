package dev.laser.primept.mixin;

import com.llamalad7.mixinextras.injector.wrapoperation.Operation;
import com.llamalad7.mixinextras.injector.wrapoperation.WrapOperation;
import com.llamalad7.mixinextras.sugar.Local;
import dev.laser.primept.WorldFeatures;
import java.util.List;
import net.minecraft.client.renderer.StagedVertexBuffer;
import net.minecraft.client.renderer.feature.FeatureFrameContext;
import net.minecraft.client.renderer.feature.ItemFeatureRenderer;
import net.minecraft.client.renderer.feature.RenderTypeFeatureRenderer;
import net.minecraft.client.renderer.feature.TextFeatureRenderer;
import net.minecraft.client.renderer.feature.submit.SubmitNode;
import net.minecraft.client.renderer.rendertype.PreparedRenderType;
import net.minecraft.client.renderer.rendertype.RenderType;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;

@Mixin(RenderTypeFeatureRenderer.class)
abstract class WorldFeatureGroupMixin {
    @WrapOperation(method = "prepareGroup",
                   at = @At(value = "INVOKE",
                            target = "Lnet/minecraft/client/renderer/feature/"
                                     + "RenderTypeFeatureRenderer;buildGroup(Lnet/minecraft/client/"
                                     + "renderer/feature/FeatureFrameContext;Ljava/util/List;)V"))
    private void
    primept$mesh(RenderTypeFeatureRenderer<?> renderer, FeatureFrameContext context,
                 List<? extends SubmitNode> nodes, Operation<Void> build) {
        if (!WorldFeatures.active()) {
            build.call(renderer, context, nodes);
            return;
        }
        var pages = (WorldFeatures.Pages)context.stagedVertexBuffer();
        for (var node : nodes) {
            if (node instanceof ItemFeatureRenderer.Submit item &&
                WorldFeatures.capturedItem(item.quads()))
                continue;
            WorldFeatures.text(node instanceof TextFeatureRenderer.Submit text &&
                               text.lightCoords() == 0xf000f0);
            try {
                build.call(renderer, context, List.of(node));
                pages.primept$finish();
            } finally {
                WorldFeatures.text(false);
            }
        }
    }
}

@Mixin(targets = "net.minecraft.client.renderer.feature.RenderTypeFeatureRenderer$Group")
abstract class WorldFeatureMaterialMixin {
    @Inject(method = "getOrAddDraw", at = @At("RETURN"))
    private void primept$material(RenderType type,
                                  CallbackInfoReturnable<StagedVertexBuffer.Draw> ci,
                                  @Local PreparedRenderType prepared) {
        WorldFeatures.material(ci.getReturnValue(), type, prepared);
    }
}
