package dev.laser.primept.mixin;

import com.mojang.blaze3d.platform.NativeImage;
import com.mojang.renderpearl.api.buffers.GpuBufferSlice;
import com.mojang.renderpearl.api.textures.GpuTexture;
import com.mojang.renderpearl.backend.vulkan.VulkanCommandEncoder;
import com.mojang.renderpearl.backend.vulkan.VulkanGpuTexture;
import dev.laser.primept.WorldFeatures;
import java.nio.ByteBuffer;
import net.minecraft.client.renderer.texture.DynamicTexture;
import net.minecraft.client.renderer.texture.ReloadableTexture;
import net.minecraft.client.renderer.texture.TextureContents;
import net.minecraft.resources.Identifier;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Unique;
import org.spongepowered.asm.mixin.injection.*;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

@Mixin(VulkanGpuTexture.class)
abstract class WorldFeatureTextureMixin implements WorldFeatures.TextureSource {
    @Unique private long primept$revision;
    @Unique private NativeImage primept$source;
    @Unique private Identifier primept$asset;
    @Override
    public long primept$revision() {
        return primept$revision;
    }
    @Override
    public void primept$written() {
        ++primept$revision;
    }
    @Override
    public NativeImage primept$pixels() {
        return primept$source;
    }
    @Override
    public Identifier primept$resource() {
        return primept$asset;
    }
    @Override
    public void primept$resource(Identifier id) {
        primept$asset = id;
    }
    @Override
    public void primept$pixels(NativeImage image) {
        primept$source = image;
        primept$written();
    }
}

@Mixin(ReloadableTexture.class)
abstract class WorldFeatureResourceTextureMixin {
    @Inject(method = "apply", at = @At("RETURN"))
    private void primept$source(TextureContents contents, CallbackInfo ci) {
        var texture = (ReloadableTexture)(Object)this;
        if (texture.getTexture() instanceof WorldFeatures.TextureSource source)
            source.primept$resource(texture.resourceId());
    }
}

@Mixin(DynamicTexture.class)
abstract class WorldFeatureDynamicTextureMixin {
    @Inject(method = "upload", at = @At("RETURN"))
    private void primept$source(CallbackInfo ci) {
        var texture = (DynamicTexture)(Object)this;
        if (texture.getTexture() instanceof WorldFeatures.TextureSource source)
            source.primept$pixels(texture.getPixels());
    }
}

@Mixin(VulkanCommandEncoder.class)
abstract class WorldFeatureTextureWritesMixin {
    @Inject(method = "writeToTexture", at = @At("RETURN"))
    private void primept$write(GpuTexture texture, ByteBuffer source, int mip, int layer, int x,
                               int y, int w, int h, CallbackInfo ci) {
        ((WorldFeatures.TextureSource)texture).primept$written();
    }

    @Inject(method = "copyBufferToTexture", at = @At("RETURN"))
    private void primept$upload(GpuBufferSlice source, int offset, int row, int rows, int depth,
                                GpuTexture target, int mip, int layer, int x, int y, int w, int h,
                                CallbackInfo ci) {
        ((WorldFeatures.TextureSource)target).primept$written();
    }

    @Inject(method = "copyTextureToTexture", at = @At("RETURN"))
    private void primept$copy(GpuTexture source, GpuTexture target, int mip, int x, int y, int u,
                              int v, int w, int h, CallbackInfo ci) {
        ((WorldFeatures.TextureSource)target).primept$written();
    }
}
