package dev.laser.primept;

import static org.lwjgl.vulkan.EXTRayTracingInvocationReorder.*;

import com.mojang.renderpearl.backend.vulkan.*;
import com.mojang.renderpearl.backend.vulkan.init.*;
import java.util.*;
import org.lwjgl.system.MemoryStack;
import org.lwjgl.vulkan.*;

public final class HostTracing {
    private static final List<String> EXTENSIONS =
        List.of("VK_KHR_acceleration_structure", "VK_KHR_ray_tracing_pipeline",
                "VK_KHR_deferred_host_operations");

    private static final List<String> RR_EXTENSIONS =
        List.of("VK_NVX_binary_import", "VK_NVX_image_view_handle", "VK_KHR_push_descriptor",
                "VK_KHR_buffer_device_address");
    /** 协商本管线使用的特性；设备缺少光追支持时原版仍可运行。 */
    public static FeatureSet enable(FeatureSet original, VulkanPhysicalDevice physical) {
        if (!EXTENSIONS.stream().allMatch(physical::hasDeviceExtension))
            return original;
        boolean coreSync =
            physical.vkPhysicalDeviceProperties().apiVersion() >= VK13.VK_API_VERSION_1_3;
        boolean useRr = coreSync && RR_EXTENSIONS.stream().allMatch(physical::hasDeviceExtension);
        boolean useQuery = physical.hasDeviceExtension(KHRRayQuery.VK_KHR_RAY_QUERY_EXTENSION_NAME);
        boolean useOmm =
            physical.hasDeviceExtension(
                EXTOpacityMicromap.VK_EXT_OPACITY_MICROMAP_EXTENSION_NAME) &&
            (coreSync || physical.hasDeviceExtension(
                             KHRSynchronization2.VK_KHR_SYNCHRONIZATION_2_EXTENSION_NAME));
        boolean useSer =
            physical.hasDeviceExtension(VK_EXT_RAY_TRACING_INVOCATION_REORDER_EXTENSION_NAME);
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
            var query = VkPhysicalDeviceRayQueryFeaturesKHR.calloc(stack).sType$Default();
            if (useQuery)
                features.pNext(query);
            var omm = VkPhysicalDeviceOpacityMicromapFeaturesEXT.calloc(stack).sType$Default();
            if (useOmm)
                features.pNext(omm);
            var ser = VkPhysicalDeviceRayTracingInvocationReorderFeaturesEXT.calloc(stack)
                          .sType$Default();
            if (useSer)
                features.pNext(ser);
            var privateData = VkPhysicalDevicePrivateDataFeatures.calloc(stack).sType$Default();
            if (useRr)
                features.pNext(privateData);
            VK12.vkGetPhysicalDeviceFeatures2(physical.vkPhysicalDevice(), features);
            useRr = useRr && privateData.privateData() && bda.descriptorIndexing() &&
                    bda.timelineSemaphore() &&
                    features.features().shaderStorageImageExtendedFormats() &&
                    features.features().shaderStorageImageWriteWithoutFormat();
            useQuery = useQuery && query.rayQuery();
            useOmm = useOmm && omm.micromap();
            useSer = useSer && ser.rayTracingInvocationReorder() &&
                     reorders(physical.vkPhysicalDevice(), stack);
            if (!bda.bufferDeviceAddress() || !accel.accelerationStructure() ||
                !rt.rayTracingPipeline())
                return original;
        }
        var extensions = new HashSet<>(original.extensions());
        extensions.addAll(EXTENSIONS);
        var features = new HashSet<>(original.features());
        if (useQuery) {
            extensions.add(KHRRayQuery.VK_KHR_RAY_QUERY_EXTENSION_NAME);
            features.add(
                new VulkanFeature(new VulkanPNextStruct(VkPhysicalDeviceRayQueryFeaturesKHR.class),
                                  "rayQuery", VkPhysicalDeviceRayQueryFeaturesKHR.RAYQUERY));
        }
        if (useRr) {
            extensions.addAll(RR_EXTENSIONS);
            features.add(new VulkanFeature(VulkanFeatureSets.VK10_FEATURES_STRUCT,
                                           "shaderStorageImageExtendedFormats"));
            features.add(new VulkanFeature(VulkanFeatureSets.VK10_FEATURES_STRUCT,
                                           "shaderStorageImageWriteWithoutFormat"));
            features.add(
                new VulkanFeature(VulkanFeatureSets.VK12_FEATURES_STRUCT, "timelineSemaphore"));
            features.add(
                new VulkanFeature(VulkanFeatureSets.VK12_FEATURES_STRUCT, "descriptorIndexing"));
            features.add(new VulkanFeature(
                new VulkanPNextStruct(VkPhysicalDevicePrivateDataFeatures.class), "privateData"));
        }
        if (useSer) {
            extensions.add(VK_EXT_RAY_TRACING_INVOCATION_REORDER_EXTENSION_NAME);
            features.add(new VulkanFeature(
                new VulkanPNextStruct(VkPhysicalDeviceRayTracingInvocationReorderFeaturesEXT.class),
                "rayTracingInvocationReorder",
                VkPhysicalDeviceRayTracingInvocationReorderFeaturesEXT
                    .RAYTRACINGINVOCATIONREORDER));
        }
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

    /** 只有协商齐 RR 所需的设备特性时，才会整组启用这些扩展。 */
    public static boolean rrEnabled(VulkanDevice device) {
        var caps = device.vkDevice().getCapabilities();
        return caps.VK_NVX_binary_import && caps.VK_NVX_image_view_handle &&
            caps.VK_KHR_push_descriptor && caps.VK_KHR_buffer_device_address;
    }

    private static boolean reorders(VkPhysicalDevice physical, MemoryStack stack) {
        var ser =
            VkPhysicalDeviceRayTracingInvocationReorderPropertiesEXT.calloc(stack).sType$Default();
        var properties = VkPhysicalDeviceProperties2.calloc(stack).sType$Default().pNext(ser);
        VK12.vkGetPhysicalDeviceProperties2(physical, properties);
        return ser.rayTracingInvocationReorderReorderingHint() ==
            VK_RAY_TRACING_INVOCATION_REORDER_MODE_REORDER_EXT;
    }

    /** Auto 只选择当前逻辑设备已启用且驱动报告会实际重排的路径。 */
    public static boolean serEnabled(VulkanDevice device) {
        if (!device.vkDevice().getCapabilities().VK_EXT_ray_tracing_invocation_reorder)
            return false;
        try (var stack = MemoryStack.stackPush()) {
            return reorders(device.vkDevice().getPhysicalDevice(), stack);
        }
    }
}
