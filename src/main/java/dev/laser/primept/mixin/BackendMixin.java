package dev.laser.primept.mixin;

import com.llamalad7.mixinextras.injector.ModifyExpressionValue;
import com.llamalad7.mixinextras.sugar.Local;
import com.mojang.renderpearl.backend.vulkan.VulkanBackend;
import com.mojang.renderpearl.backend.vulkan.VulkanPhysicalDevice;
import com.mojang.renderpearl.backend.vulkan.init.FeatureSet;
import dev.laser.primept.HostTracing;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;

@Mixin(VulkanBackend.class)
abstract class BackendMixin {
    @ModifyExpressionValue(
        method = "createDevice(Lcom/mojang/renderpearl/api/device/GpuDebugOptions;)Lcom/mojang/"
                 + "renderpearl/api/device/GpuDevice;",
        at = @At(value = "NEW", target = "(Ljava/lang/String;Ljava/util/Collection;)Lcom/mojang/"
                                         + "renderpearl/backend/vulkan/init/FeatureSet;"))
    private FeatureSet
    primept$features(FeatureSet original, @Local VulkanPhysicalDevice physical) {
        return HostTracing.enable(original, physical);
    }
}
