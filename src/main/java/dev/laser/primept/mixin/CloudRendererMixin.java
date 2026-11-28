package dev.laser.primept.mixin;
import com.mojang.renderpearl.api.buffers.GpuBuffer;
import dev.laser.primept.*;
import net.minecraft.client.renderer.*;
import org.spongepowered.asm.mixin.*;

@Mixin(CloudRenderer.class)
abstract class CloudRendererMixin implements CloudBuffers {
    @Shadow @Final private static int UBO_SIZE;
    @Shadow @Mutable @Final private MappableRingBuffer ubo;
    @Shadow private MappableRingBuffer utb;
    @Shadow public abstract void markForRebuild();
    @Override
    public void primept$release() {
        if (ubo != null) {
            ubo.close();
            ubo = null;
        }
        if (utb != null) {
            utb.close();
            utb = null;
        }
    }
    @Override
    public void primept$reopen() {
        if (ubo != null)
            return;
        ubo = new MappableRingBuffer(
            () -> "Cloud UBO", GpuBuffer.USAGE_UNIFORM | GpuBuffer.USAGE_MAP_WRITE, UBO_SIZE);
        markForRebuild();
    }
}
