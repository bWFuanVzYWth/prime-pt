package dev.laser.primept;

import com.mojang.blaze3d.pipeline.RenderTarget;
import com.mojang.blaze3d.systems.RenderSystem;
import com.mojang.renderpearl.backend.vulkan.VulkanGpuTexture;
import java.io.IOException;
import java.nio.file.*;
import java.util.List;
import net.fabricmc.loader.api.FabricLoader;
import net.minecraft.client.Minecraft;
import net.minecraft.client.OptionInstance;
import net.minecraft.client.renderer.state.level.LevelRenderState;
import net.minecraft.network.chat.Component;
import net.minecraft.world.attribute.EnvironmentAttributes;
import net.minecraft.world.level.dimension.DimensionType;

public final class ClientSession {
    private static final org.slf4j.Logger LOG = org.slf4j.LoggerFactory.getLogger("prime_pt");
    private static final Path CONFIG =
        FabricLoader.getInstance().getConfigDir().resolve("prime-pt-first-hit.txt");
    public enum Mode {
        OFF("Off"),
        REALTIME_PT("Realtime PT"),
        VANILLA_RT("Vanilla RT");

        final String label;
        Mode(String label) {
            this.label = label;
        }
    }
    private static final com.mojang.serialization.Codec<Mode> CODEC =
        com.mojang.serialization.Codec.STRING.xmap(Mode::valueOf, Mode::name);
    public static final OptionInstance<Mode> OPTION = new OptionInstance<>(
        "Prime Renderer", OptionInstance.noTooltip(),
        (caption, mode)
            -> Component.literal(mode.label),
        new OptionInstance.Enum<>(List.of(Mode.values()), CODEC), load(), ClientSession::set);
    public static final OptionInstance<Boolean> OMM = autoOption("Prime OMM", "prime-pt-omm.txt");
    public static final OptionInstance<Boolean> SER = autoOption("Prime SER", "prime-pt-ser.txt");
    private static OptionInstance<Boolean> autoOption(String name, String filename) {
        Path path = FabricLoader.getInstance().getConfigDir().resolve(filename);
        boolean auto = true;
        try {
            if (Files.isRegularFile(path))
                auto = !Files.readString(path).trim().equalsIgnoreCase("off");
        } catch (IOException error) {
            LOG.warn("Cannot read {} setting", name, error);
        }
        return new OptionInstance<>(
            name, OptionInstance.noTooltip(),
            (caption, enabled)
                -> Component.literal(enabled ? "Auto" : "Off"),
            new OptionInstance.Enum<>(List.of(true, false), com.mojang.serialization.Codec.BOOL),
            auto, enabled -> {
                reset();
                try {
                    Files.writeString(path, enabled ? "auto" : "off");
                } catch (IOException error) {
                    LOG.warn("Cannot save {} setting", name, error);
                }
            });
    }
    private static TerrainBatch batch;
    private static LiveNative gpu;
    private static DynamicCapture dynamic;
    /** 采集本帧可见的移动方块和面向相机的粒子。 */
    public static synchronized void extract(
        net.minecraft.client.Camera camera, float ticks,
        net.minecraft.client.renderer.state.level.ParticlesRenderState particles) {
        if (dynamic != null) {
            try {
                dynamic.extract(camera, ticks, particles);
            } catch (Throwable error) {
                fail(error);
            }
        }
    }

    private static boolean failed;

    /** 在交接世界绘制前完成选中管线、纹理目录与模型模板的创建。 */
    public static synchronized boolean prepare() {
        if (OPTION.get() == Mode.OFF || failed)
            return false;
        var mc = Minecraft.getInstance();
        if (mc.player == null || mc.level == null)
            return false;
        if (dynamic != null && dynamic.matches(mc))
            return true;
        try {
            if (gpu == null) {
                var backend = ((dev.laser.primept.mixin.DeviceAccess)RenderSystem.getDevice())
                                  .primept$backend();
                if (!(backend instanceof
                      com.mojang.renderpearl.backend.vulkan.VulkanDevice device) ||
                    !HostTracing.enabled(device))
                    throw new IllegalStateException("Host Vulkan ray tracing is unavailable");
                boolean omm =
                    OMM.get() && device.vkDevice().getCapabilities().VK_EXT_opacity_micromap;
                boolean ser = SER.get() && HostTracing.serEnabled(device);
                gpu = new LiveNative(device, OPTION.get() == Mode.VANILLA_RT, omm, ser);
                batch = new TerrainBatch();
            }
            // 先提交烘焙方块目录，再一次性安装实例模板。成功后才允许新一代进入提取。
            batch.update(mc, gpu, mc.player.blockPosition());
            var resources = new TerrainPacket();
            var next = new DynamicCapture(mc, resources);
            gpu.models(resources.bytes());
            dynamic = next;
            LOG.info("Prepared {} scene (opacity micromaps {}, shader execution reordering {})",
                     OPTION.get(), gpu.omm ? "on" : "off", gpu.ser ? "on" : "off");
            return true;
        } catch (Throwable error) {
            fail(error);
            return false;
        }
    }

    /** 释放失败的会话，关闭再开启选项后允许重试。 */
    public static synchronized void fail(Throwable error) {
        try {
            reset();
        } finally {
            failed = true;
        }
        LOG.error("Prime session failed; restoring vanilla rendering", error);
    }

    private static Mode load() {
        try {
            if (Files.isRegularFile(CONFIG)) {
                return switch (Files.readString(CONFIG).trim()) {
                    case "true", "REALTIME_PT" -> Mode.REALTIME_PT;
                    case "VANILLA_RT" -> Mode.VANILLA_RT;
                    default -> Mode.OFF;
                };
            }
        } catch (IOException e) {
            LOG.warn("Cannot read renderer setting", e);
        }
        return Mode.OFF;
    }

    private static void set(Mode mode) {
        reset();
        try {
            Files.writeString(CONFIG, mode.name());
        } catch (IOException e) {
            LOG.warn("Cannot save renderer setting", e);
        }
    }
    /** 游戏退出世界、切换维度或关闭显示时释放资源。 */
    public static synchronized void reset() {
        var previous = gpu;
        gpu = null;
        if (batch != null)
            batch.close();
        batch = null;
        dynamic = null;

        failed = false;
        if (previous != null)
            previous.close();
    }

    /** 下一次提交前重新编译变化的地形。 */
    public static synchronized void invalidate(int x, int y, int z) {
        if (gpu != null)
            gpu.dirty(x, y, z, 0);
    }

    /** 区块数据、邻域或生物群系变化后重新捕获受影响的列。 */
    public static synchronized void columnChanged(int x, int z, boolean available) {
        if (gpu != null)
            gpu.dirty(x, 0, z, available ? 1 : 2);
    }

    private static long atlas(net.minecraft.resources.Identifier id) {
        return ((com.mojang.renderpearl.backend.vulkan.VulkanGpuTextureView)Minecraft.getInstance()
                    .getTextureManager()
                    .getTexture(id)
                    .getTextureView())
            .vkImageView();
    }
    /** 转发当前相机和宿主附件，在世界绘制入口交接队列。 */
    public static synchronized void forwardFrame(LevelRenderState levelState, RenderTarget target) {
        var state = levelState.cameraRenderState;
        if (gpu == null || !state.initialized || target.width <= 0 || target.height <= 0)
            return;
        var mc = Minecraft.getInstance();
        if (mc.level == null || mc.player == null)
            return;
        try {
            batch.update(mc, gpu, mc.player.blockPosition());

            var color = (VulkanGpuTexture)target.getColorTexture();
            var depth = (VulkanGpuTexture)target.getDepthTexture();
            var camera = gpu.camera;
            camera.clear();
            camera.putDouble(state.pos.x).putDouble(state.pos.y).putDouble(state.pos.z);
            state.viewRotationMatrix.get(24, camera);
            state.projectionMatrix.get(88, camera);
            var light = mc.level.cardinalLighting();
            camera.position(152);
            camera.putFloat(light.down())
                .putFloat(light.up())
                .putFloat(light.north())
                .putFloat(light.south())
                .putFloat(light.west())
                .putFloat(light.east());
            // SkyRenderer 把正 Y 先绕 X 转太阳角，再绕 Y 转 -90°。
            if (OPTION.get() == Mode.REALTIME_PT &&
                mc.level.dimensionType().skybox() == DimensionType.Skybox.OVERWORLD) {
                float degrees = mc.gameRenderer.mainCamera().attributeProbe().getValue(
                    EnvironmentAttributes.SUN_ANGLE, levelState.worldPartialTicks);
                double angle = Math.toRadians(degrees);
                camera.putFloat((float)-Math.sin(angle))
                    .putFloat((float)Math.cos(angle))
                    .putFloat(0);
            } else {
                camera.putFloat(0).putFloat(0).putFloat(0);
            }
            // 在借出附件前提交宿主此前录制的命令，保持同一队列的执行顺序。
            RenderSystem.getDevice().createCommandEncoder().submit();
            boolean drawn = gpu.frame(
                camera.rewind(), color.vkImage(), depth.vkImage(),
                atlas(net.minecraft.client.renderer.texture.TextureAtlas.LOCATION_BLOCKS),
                atlas(net.minecraft.client.renderer.texture.TextureAtlas.LOCATION_PARTICLES),
                atlas(net.minecraft.client.renderer.texture.TextureAtlas.LOCATION_ITEMS),
                dynamic.bytes(), target.width, target.height);
            var connection = mc.getConnection();
            if (drawn && connection != null && mc.level.hasChunkAt(state.blockPos)) {
                var ready = connection.getPlayerCompiledSectionCallback();
                if (ready != null)
                    ready.run();
            }
        } catch (Throwable e) {
            fail(e);
        }
    }
}
