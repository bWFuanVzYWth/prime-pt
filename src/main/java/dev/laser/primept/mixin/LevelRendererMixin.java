package dev.laser.primept.mixin;
import com.mojang.blaze3d.pipeline.RenderTarget;
import com.mojang.renderpearl.api.textures.GpuSampler;
import dev.laser.primept.*;
import net.minecraft.client.Minecraft;
import net.minecraft.client.renderer.*;
import org.spongepowered.asm.mixin.*;
import org.spongepowered.asm.mixin.injection.*;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

@Mixin(LevelRenderer.class)
abstract class LevelRendererMixin implements WorldRaster {
    @Shadow @Final private RenderTarget entityOutlineTarget;
    @Shadow @Final private CloudRenderer cloudRenderer;
    @Shadow @Mutable @Final private WorldBorderRenderer worldBorderRenderer;
    @Shadow private SkyRenderer skyRenderer;
    @Shadow private GpuSampler chunkLayerSampler;
    @Shadow @Final private WeatherEffectRenderer weatherEffectRenderer;
    @Shadow public abstract void resetLevelRenderData();
    @Unique private Mode primept$mode = Mode.VANILLA;

    @Override
    public Mode primept$mode() {
        return primept$mode;
    }

    @Override
    public Mode primept$update(Runnable rebuildTracking) {
        if (primept$mode == Mode.RESTORING)
            return primept$restore(rebuildTracking);
        if (ClientSession.prepare()) {
            if (primept$mode == Mode.PRIME)
                return primept$mode;
            try {
                primept$releaseRaster();
                primept$mode = Mode.PRIME;
                return primept$mode;
            } catch (RuntimeException e) {
                ClientSession.fail(e);
            }
        } else if (primept$mode == Mode.VANILLA)
            return primept$mode;
        primept$mode = Mode.RESTORING;
        return primept$restore(rebuildTracking);
    }

    @Unique
    private Mode primept$restore(Runnable rebuildTracking) {
        try {
            primept$restoreRaster();
            rebuildTracking.run();
            primept$mode = Mode.VANILLA;
        } catch (RuntimeException e) {
            org.slf4j.LoggerFactory.getLogger("prime_pt")
                .warn("World raster restore will retry", e);
        }
        return primept$mode;
    }

    // 切换只处置这些世界资源。天空、天气与采样器由原版首次使用时重建。
    @Unique
    private void primept$releaseRaster() {
        resetLevelRenderData();
        entityOutlineTarget.destroyBuffers();
        if (skyRenderer != null) {
            skyRenderer.close();
            skyRenderer = null;
        }
        if (chunkLayerSampler != null) {
            chunkLayerSampler.close();
            chunkLayerSampler = null;
        }
        if (worldBorderRenderer != null) {
            worldBorderRenderer.close();
            worldBorderRenderer = null;
        }
        weatherEffectRenderer.close();
        ((CloudBuffers)cloudRenderer).primept$release();
    }

    @Unique
    private void primept$restoreRaster() {
        var target = Minecraft.getInstance().gameRenderer.mainRenderTarget();
        if (entityOutlineTarget.getColorTextureView() == null ||
            entityOutlineTarget.width != target.width ||
            entityOutlineTarget.height != target.height)
            entityOutlineTarget.resize(target.width, target.height);
        if (worldBorderRenderer == null)
            worldBorderRenderer = new WorldBorderRenderer();
        ((CloudBuffers)cloudRenderer).primept$reopen();
    }

    @Inject(method = "close", at = @At("HEAD"), cancellable = true)
    private void primept$close(CallbackInfo ci) {
        if (primept$mode != Mode.VANILLA) {
            primept$releaseRaster();
            ci.cancel();
        }
    }

    @Inject(method = {"resize", "endFrame", "blitEntityOutline"}, at = @At("HEAD"),
            cancellable = true)
    private void primept$skipClosedResources(CallbackInfo ci) {
        if (primept$mode != Mode.VANILLA)
            ci.cancel();
    }

    @Inject(method = "render", at = @At("HEAD"), cancellable = true)
    private void primept$render(CallbackInfo ci) {
        if (primept$mode == Mode.VANILLA)
            return;
        var game = Minecraft.getInstance().gameRenderer;
        if (primept$mode == Mode.PRIME)
            ClientSession.forwardFrame(game.gameRenderState().levelRenderState.cameraRenderState,
                                       game.mainRenderTarget());
        ci.cancel();
    }
}
