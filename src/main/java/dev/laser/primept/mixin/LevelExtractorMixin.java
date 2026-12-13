package dev.laser.primept.mixin;
import dev.laser.primept.*;
import net.minecraft.client.*;
import net.minecraft.client.multiplayer.ClientLevel;
import net.minecraft.client.renderer.*;
import net.minecraft.client.renderer.extract.LevelExtractor;
import net.minecraft.client.renderer.state.level.*;
import org.spongepowered.asm.mixin.*;
import org.spongepowered.asm.mixin.injection.*;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

@Mixin(LevelExtractor.class)
abstract class LevelExtractorMixin {
    @Shadow private ClientLevel level;
    @Shadow @Final private LevelRenderer levelRenderer;
    @Shadow @Final private LevelRenderState levelRenderState;
    @Shadow private SectionUpdateTracker sectionUpdateTracker;
    @Shadow public abstract void allChanged();
    @Shadow
    private void extractPlayerState(Camera camera, DeltaTracker delta, float ticks,
                                    PlayerRenderState player) {
        throw new AssertionError();
    }

    @Shadow
    private void extractBlockOutline(Camera camera, LevelRenderState state) {
        throw new AssertionError();
    }

    @Shadow
    private void extractBlockDestroyAnimation(Camera camera, LevelRenderState state) {
        throw new AssertionError();
    }

    @Inject(method = "extract", at = @At("HEAD"), cancellable = true)
    private void primept$extract(DeltaTracker delta, Camera camera, float ticks, CallbackInfo ci) {
        var raster = (WorldRaster)levelRenderer;
        var mode = raster.primept$update(this::primept$rebuildTracking);
        if (mode != WorldRaster.Mode.VANILLA) {
            sectionUpdateTracker = null;
            levelRenderState.reset();
            levelRenderState.gameTime = level.getGameTime();
            levelRenderState.worldPartialTicks = ticks;
            extractPlayerState(camera, delta, ticks, levelRenderState.playerRenderState);
            if (mode == WorldRaster.Mode.PRIME) {
                var mc = Minecraft.getInstance();
                if (!PtSettings.of(mc.options).offline()) {
                    if (mc.gameRenderer.shouldRenderBlockOutline())
                        extractBlockOutline(camera, levelRenderState);
                    extractBlockDestroyAnimation(camera, levelRenderState);
                }
                ClientSession.extract(camera, ticks, levelRenderState);
            }
            level.getChunkSource().flipUpdateTrackingSets();
            ci.cancel();
        }
    }

    @Unique
    private void primept$rebuildTracking() {
        allChanged();
        // 重建遮挡图需要当前已加载区块的完整状态，包括切换前已经加载的区块。
        var cache = level.getChunkSource();
        cache.flipUpdateTrackingSets();
        var chunks = cache.storage.chunks;
        for (int i = 0; i < chunks.length(); i++) {
            var chunk = chunks.get(i);
            if (chunk != null)
                cache.storage.onChunkAdded(chunk);
        }
    }

    @Inject(method = {"allChanged", "queueTransientBlock"}, at = @At("HEAD"), cancellable = true)
    private void primept$skipTerrainWork(CallbackInfo ci) {
        if (((WorldRaster)levelRenderer).primept$mode() == WorldRaster.Mode.PRIME)
            ci.cancel();
    }

    // 栅格跟踪停用时在展开 3×3×3 邻域之前返回。PT 只接收已生效的世界事件。
    @Inject(
        method = {"setBlockDirty(Lnet/minecraft/core/BlockPos;Z)V",
                  "setBlockDirty(Lnet/minecraft/core/BlockPos;Lnet/minecraft/world/level/"
                      +
                      "block/state/BlockState;Lnet/minecraft/world/level/block/state/BlockState;)V",
                  "setBlocksDirty(IIIIII)V", "setSectionRangeDirty(IIIIII)V",
                  "setSectionDirty(IIIZ)V"},
        at = @At("HEAD"), cancellable = true)
    private void primept$skipRasterDirty(CallbackInfo ci) {
        if (sectionUpdateTracker == null)
            ci.cancel();
    }
}
