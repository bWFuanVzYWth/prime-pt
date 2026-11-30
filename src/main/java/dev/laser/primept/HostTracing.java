package dev.laser.primept;

import com.mojang.renderpearl.backend.vulkan.*;
import com.mojang.renderpearl.backend.vulkan.init.*;
import java.util.*;
import org.lwjgl.system.MemoryStack;
import org.lwjgl.vulkan.*;

public final class HostTracing {
    private static final List<String> EXTENSIONS =
        List.of("VK_KHR_acceleration_structure", "VK_KHR_ray_tracing_pipeline",
                "VK_KHR_deferred_host_operations");

    /** 协商本管线使用的特性；设备缺少光追支持时原版仍可运行。 */
    public static FeatureSet enable(FeatureSet original, VulkanPhysicalDevice physical) {
        if (!EXTENSIONS.stream().allMatch(physical::hasDeviceExtension))
            return original;
        boolean coreSync =
            physical.vkPhysicalDeviceProperties().apiVersion() >= VK13.VK_API_VERSION_1_3;
        boolean useOmm =
            physical.hasDeviceExtension(
                EXTOpacityMicromap.VK_EXT_OPACITY_MICROMAP_EXTENSION_NAME) &&
            (coreSync || physical.hasDeviceExtension(
                             KHRSynchronization2.VK_KHR_SYNCHRONIZATION_2_EXTENSION_NAME));
        try (var stack = MemoryStack.stackPush()) {
            var bda = VkPhysicalDeviceVulkan12Features.calloc(stack).sType$Default();
            var accel =
                VkPhysicalDeviceAccelerationStructureFeaturesKHR.calloc(stack).sType$Default();
            var rt = VkPhysicalDeviceRayTracingPipelineFeaturesKHR.calloc(stack).sType$Default();
            var features = VkPhysicalDeviceFeatures2.calloc(stack)
                               .sType$Default()
                               .pNext(bda)
                               .pNext(accel)
                               .pNext(rt);
            var omm = VkPhysicalDeviceOpacityMicromapFeaturesEXT.calloc(stack).sType$Default();
            if (useOmm)
                features.pNext(omm);
            VK12.vkGetPhysicalDeviceFeatures2(physical.vkPhysicalDevice(), features);
            useOmm = useOmm && omm.micromap();
            if (!bda.bufferDeviceAddress() || !accel.accelerationStructure() ||
                !rt.rayTracingPipeline())
                return original;
        }
        var extensions = new HashSet<>(original.extensions());
        extensions.addAll(EXTENSIONS);
        var features = new HashSet<>(original.features());
        if (useOmm) {
            if (!coreSync)
                extensions.add(KHRSynchronization2.VK_KHR_SYNCHRONIZATION_2_EXTENSION_NAME);
            extensions.add(EXTOpacityMicromap.VK_EXT_OPACITY_MICROMAP_EXTENSION_NAME);
            features.add(new VulkanFeature(
                new VulkanPNextStruct(VkPhysicalDeviceOpacityMicromapFeaturesEXT.class), "micromap",
                VkPhysicalDeviceOpacityMicromapFeaturesEXT.MICROMAP));
        }
        features.add(new VulkanFeature(VulkanFeatureSets.VK12_FEATURES_STRUCT,
                                       "bufferDeviceAddress",
                                       VkPhysicalDeviceVulkan12Features.BUFFERDEVICEADDRESS));
        features.add(new VulkanFeature(
            new VulkanPNextStruct(VkPhysicalDeviceAccelerationStructureFeaturesKHR.class),
            "accelerationStructure",
            VkPhysicalDeviceAccelerationStructureFeaturesKHR.ACCELERATIONSTRUCTURE));
        features.add(new VulkanFeature(
            new VulkanPNextStruct(VkPhysicalDeviceRayTracingPipelineFeaturesKHR.class),
            "rayTracingPipeline",
            VkPhysicalDeviceRayTracingPipelineFeaturesKHR.RAYTRACINGPIPELINE));
        return new FeatureSet(original.name(), Set.copyOf(extensions), Set.copyOf(features),
                              original.condition());
    }

    /** 查询当前逻辑设备是否启用了追踪管线。 */
    public static boolean enabled(VulkanDevice device) {
        return device.vkDevice().getCapabilities().VK_KHR_ray_tracing_pipeline;
    }
}
