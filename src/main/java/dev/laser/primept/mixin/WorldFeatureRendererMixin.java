package dev.laser.primept.mixin;

import com.mojang.blaze3d.vertex.PoseStack;
import dev.laser.primept.WorldFeatures;
import net.minecraft.client.Camera;
import net.minecraft.client.Minecraft;
import net.minecraft.client.renderer.LevelRenderer;
import net.minecraft.client.renderer.SubmitNodeCollector;
import net.minecraft.client.renderer.SubmitNodeStorage;
import net.minecraft.client.renderer.feature.FeatureRenderDispatcher;
import net.minecraft.client.renderer.feature.ModelFeatureRenderer.CrumblingOverlay;
import net.minecraft.client.renderer.state.level.LevelRenderState;
import net.minecraft.world.level.block.entity.*;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import org.spongepowered.asm.mixin.Final;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Shadow;
import org.spongepowered.asm.mixin.Unique;

@Mixin(LevelRenderer.class)
abstract class WorldFeatureRendererMixin implements WorldFeatures.Renderer {
    @Shadow @Final private FeatureRenderDispatcher featureRenderDispatcher;
    @Shadow
    private void submitEntities(PoseStack stack, LevelRenderState state,
                                SubmitNodeCollector collector) {
        throw new AssertionError();
    }
    @Shadow
    private void submitBlockEntities(PoseStack stack, LevelRenderState state,
                                     SubmitNodeCollector collector) {
        throw new AssertionError();
    }

    @Shadow
    private void submitBlockDestroyAnimation(PoseStack stack, SubmitNodeCollector collector,
                                             LevelRenderState state) {
        throw new AssertionError();
    }

    @Override
    public void primept$collectFeatures(Camera camera, LevelRenderState features, float ticks) {
        var mc = Minecraft.getInstance();
        var renderer = (LevelRenderer)(Object)this;
        var level = mc.level;
        var eye = camera.position();
        var pose = new PoseStack();
        var blocks = renderer.blockEntityRenderDispatcher();
        blocks.prepare(eye);
        var globals = level.getGloballyRenderedBlockEntities();
        var center = camera.blockPosition();
        int radius = mc.options.getEffectiveRenderDistance();
        for (int z = (center.getZ() >> 4) - radius; z <= (center.getZ() >> 4) + radius; ++z) {
            for (int x = (center.getX() >> 4) - radius; x <= (center.getX() >> 4) + radius; ++x) {
                var chunk = level.getChunkSource().getChunk(x, z, ChunkStatus.FULL, false);
                if (chunk == null)
                    continue;
                for (var block : chunk.getBlockEntities().values()) {
                    if (block.isRemoved() || !primept$hasModel(block) || globals.contains(block))
                        continue;
                    var overlay = primept$cracks(block, features);
                    var captured = blocks.tryExtractRenderState(block, ticks, overlay, false);
                    if (captured != null)
                        features.blockEntityRenderStates.add(captured);
                }
            }
        }
        for (var block : globals) {
            if (!block.isRemoved() && block instanceof BeaconBlockEntity) {
                var captured = blocks.tryExtractRenderState(block, ticks, null, true);
                if (captured != null)
                    features.blockEntityRenderStates.add(captured);
            }
        }
        if (features.entityRenderStates.isEmpty() && features.blockEntityRenderStates.isEmpty() &&
            features.blockBreakingRenderStates.isEmpty())
            return;
        var nodes = new SubmitNodeStorage();
        submitEntities(pose, features, nodes);
        submitBlockEntities(pose, features, nodes);
        submitBlockDestroyAnimation(pose, nodes, features);
        featureRenderDispatcher.prepareFrame(nodes).close();
    }

    @Unique
    private static boolean primept$hasModel(BlockEntity block) {
        return block instanceof SignBlockEntity || block instanceof BeaconBlockEntity ||
            block instanceof ChestBlockEntity || block instanceof EnderChestBlockEntity ||
            block instanceof ShulkerBoxBlockEntity || block instanceof SkullBlockEntity ||
            block instanceof BannerBlockEntity || block instanceof DecoratedPotBlockEntity ||
            block instanceof CopperGolemStatueBlockEntity || block instanceof ConduitBlockEntity;
    }

    @Unique
    private static CrumblingOverlay primept$cracks(BlockEntity block, LevelRenderState features) {
        var pos = block.getBlockPos();
        for (var breaking : features.blockBreakingRenderStates) {
            if (pos.equals(breaking.blockPos())) {
                var eye = features.cameraRenderState.pos;
                var pose = new PoseStack();
                pose.translate(pos.getX() - eye.x, pos.getY() - eye.y, pos.getZ() - eye.z);
                return new CrumblingOverlay(breaking.progress(), pose.last());
            }
        }
        return null;
    }
}
