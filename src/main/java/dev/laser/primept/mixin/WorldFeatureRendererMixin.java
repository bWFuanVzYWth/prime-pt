package dev.laser.primept.mixin;

import com.mojang.blaze3d.vertex.PoseStack;
import dev.laser.primept.WorldFeatures;
import net.minecraft.client.Camera;
import net.minecraft.client.Minecraft;
import net.minecraft.client.renderer.LevelRenderer;
import net.minecraft.client.renderer.SubmitNodeCollector;
import net.minecraft.client.renderer.SubmitNodeStorage;
import net.minecraft.client.renderer.feature.FeatureRenderDispatcher;
import net.minecraft.client.renderer.state.level.CameraRenderState;
import net.minecraft.client.renderer.state.level.LevelRenderState;
import net.minecraft.world.entity.decoration.ItemFrame;
import net.minecraft.world.entity.decoration.painting.Painting;
import net.minecraft.world.level.block.entity.BeaconBlockEntity;
import net.minecraft.world.level.block.entity.SignBlockEntity;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import org.spongepowered.asm.mixin.Final;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Shadow;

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

    @Override
    public void primept$collectFeatures(Camera camera, CameraRenderState state, float ticks) {
        var mc = Minecraft.getInstance();
        var renderer = (LevelRenderer)(Object)this;
        var level = mc.level;
        var eye = camera.position();
        var features = new LevelRenderState();
        features.cameraRenderState = state;
        var entities = renderer.entityRenderDispatcher();
        entities.prepare(camera, mc.crosshairPickEntity);
        for (var entity : level.entitiesForRendering()) {
            if ((entity instanceof Painting || entity instanceof ItemFrame) &&
                entity.shouldRender(eye.x, eye.y, eye.z))
                features.entityRenderStates.add(entities.extractEntity(entity, ticks));
        }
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
                    if (block.isRemoved() || globals.contains(block) ||
                        !(block instanceof SignBlockEntity || block instanceof BeaconBlockEntity))
                        continue;
                    var captured = blocks.tryExtractRenderState(block, ticks, null, false);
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
        if (features.entityRenderStates.isEmpty() && features.blockEntityRenderStates.isEmpty())
            return;
        var nodes = new SubmitNodeStorage();
        var pose = new PoseStack();
        submitEntities(pose, features, nodes);
        submitBlockEntities(pose, features, nodes);
        featureRenderDispatcher.prepareFrame(nodes).close();
    }
}
