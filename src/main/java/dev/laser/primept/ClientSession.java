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
        REALTIME_RR("Realtime PT + DLSS RR"),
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
    public enum DlssQuality {
        DLAA("DLAA", 0),
        QUALITY("Quality", 1),
        BALANCED("Balanced", 2),
        PERFORMANCE("Performance", 3),
        ULTRA_PERFORMANCE("Ultra Performance", 4);
        final String label;
        final int sdkValue;
        DlssQuality(String label, int sdkValue) {
            this.label = label;
            this.sdkValue = sdkValue;
        }
    }
    private static final Path DLSS_CONFIG = CONFIG.resolveSibling("prime-pt-dlss-quality.txt");
    private static DlssQuality loadDlssQuality() {
        try {
            if (Files.isRegularFile(DLSS_CONFIG))
                return DlssQuality.valueOf(Files.readString(DLSS_CONFIG).trim());
        } catch (IOException | IllegalArgumentException error) {
            LOG.warn("Cannot read DLSS quality", error);
        }
        return DlssQuality.PERFORMANCE;
    }
    public static final OptionInstance<DlssQuality> DLSS_QUALITY = new OptionInstance<>(
        "Prime DLSS Quality", OptionInstance.noTooltip(),
        (caption, value)
            -> Component.literal(value.label),
        new OptionInstance.Enum<>(
            List.of(DlssQuality.values()),
            com.mojang.serialization.Codec.STRING.xmap(DlssQuality::valueOf, DlssQuality::name)),
        loadDlssQuality(), value -> {
            try {
                Files.writeString(DLSS_CONFIG, value.name());
            } catch (IOException error) {
                LOG.warn("Cannot save DLSS quality", error);
            }
        });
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
    private static final Path BUILD_CONFIG =
        FabricLoader.getInstance().getConfigDir().resolve("prime-pt-build-budget.txt");
    private static final int MAX_BUILDS = 64;
    private static int loadBuildBudget() {
        try {
            if (Files.isRegularFile(BUILD_CONFIG))
                return Math.clamp(Integer.parseInt(Files.readString(BUILD_CONFIG).trim()), 0,
                                  MAX_BUILDS);
        } catch (IOException | NumberFormatException error) {
            LOG.warn("Cannot read build budget", error);
        }
        return 8;
    }

    // 一个 virtual section 约含 4×4×4 个 Minecraft section。
    public static final OptionInstance<Integer> BUILD_BUDGET = new OptionInstance<>(
        "Prime Build Budget",
        OptionInstance.cachedConstantTooltip(
            Component.literal("Virtual sections per frame. One virtual section spans about 4 × 4 "
                              + "× 4 Minecraft sections.")),
        (caption, value)
            -> caption.copy().append(": " + value),
        new OptionInstance.IntRange(0, MAX_BUILDS), loadBuildBudget(), value -> {
            try {
                Files.writeString(BUILD_CONFIG, value.toString());
            } catch (IOException error) {
                LOG.warn("Cannot save build budget", error);
            }
        });
    private static TerrainBatch batch;
    private static LiveNative gpu;
    private static DynamicCapture dynamic;
    /** 本帧已经进入 PT 的第一人称物品层不再由栅格覆盖；未捕获的特殊模型继续原版提交。 */
    public static boolean capturedFirstPersonItem(
        net.minecraft.world.item.ItemDisplayContext context,
        net.minecraft.client.resources.model.geometry.ItemQuads quads) {
        return gpu != null && gpu.physical && dynamic != null &&
            (context == net.minecraft.world.item.ItemDisplayContext.FIRST_PERSON_LEFT_HAND ||
             context == net.minecraft.world.item.ItemDisplayContext.FIRST_PERSON_RIGHT_HAND) &&
            dynamic.capturedFirstPerson(quads);
    }
    /** 采集本帧可见的移动方块和面向相机的粒子。 */
    public static synchronized void extract(
        net.minecraft.client.Camera camera, float ticks,
        net.minecraft.client.renderer.state.level.ParticlesRenderState particles,
        net.minecraft.client.renderer.state.level.CameraRenderState cameraState,
        net.minecraft.client.renderer.state.level.PlayerRenderState playerState) {
        if (dynamic != null) {
            try {
                dynamic.extract(camera, ticks, particles, cameraState, playerState);
            } catch (Throwable error) {
                fail(error);
            }
        }
    }

    private static boolean failed;

    /** 在交接世界绘制前完成选中管线、纹理目录与模型模板的创建。 */
    public static synchronized boolean prepare() {
        var mc = Minecraft.getInstance();
        String source = System.getProperty("primept.exportSave");
        if (source != null && mc.level != null && mc.player != null) {
            System.clearProperty("primept.exportSave");
            try {
                SectionExport.run(mc, Path.of(source),
                                  Path.of(System.getProperty("primept.exportOutput")),
                                  System.getProperty("primept.exportWriter"));
                mc.stop();
            } catch (Exception e) {
                throw new IllegalStateException("section export failed", e);
            }
            return false;
        }
        if (OPTION.get() == Mode.OFF || failed)
            return false;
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
                boolean rr = OPTION.get() == Mode.REALTIME_RR;
                if (rr && !device.vkDevice().getCapabilities().VK_NVX_binary_import)
                    throw new IllegalStateException("DLSS RR is unavailable on the host device");
                gpu = new LiveNative(device, OPTION.get() == Mode.VANILLA_RT, omm, ser, rr);
                batch = new TerrainBatch(mc);
            }
            // 先提交烘焙方块目录，再一次性安装实例模板。成功后才允许新一代进入提取。
            batch.update(mc, gpu, mc.player.blockPosition(), 0);
            var resources = new TerrainPacket(true);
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
                    case "true", "REALTIME_PT", "RESTIR_ENHANCED", "RESTIR_CONDITIONAL",
                        "RESTIR_CONDITIONAL_PAIRED" ->
                        Mode.REALTIME_PT;
                    case "REALTIME_RR" -> Mode.REALTIME_RR;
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
        batch = null;
        dynamic = null;

        failed = false;
        if (previous != null)
            previous.close();
    }

    /** 允许触发静态地形更新的世界事件。方块使用世界坐标，列事件使用区块 X/Z。 */
    public enum TerrainEvent {
        BLOCK_CHANGED(0),
        COLUMN_LOADED(1),
        COLUMN_REMOVED(2),
        BIOMES_CHANGED(3);
        final int wireId;
        TerrainEvent(int wireId) {
            this.wireId = wireId;
        }
    }

    /** 一个已生效的世界事件只跨一次 FFM 边界，脏槽由持有覆盖的原生会话合并。 */
    public static synchronized void terrainChanged(TerrainEvent event, int x, int y, int z) {
        if (gpu != null)
            gpu.terrainChanged(x, y, z, event);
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
            var player = mc.player.blockPosition();
            int settings = batch.update(mc, gpu, player, BUILD_BUDGET.get());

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
            if (gpu.physical &&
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
            camera.putInt(switch (mc.gameRenderer.mainCamera().getFluidInCamera()) {
                case WATER -> 1;
                default -> 0;
            });
            camera.putInt(DLSS_QUALITY.get().sdkValue);
            var display = ((DisplaySettings.Owner)mc.options).primept$displaySettings();
            camera.putFloat(display.hue.get() / 100.0f);
            camera.putFloat(display.saturation.get() / 100.0f);
            camera.putInt(display.bloom.get() ? 1 : 0);
            var solar = ((DisplaySettings.Owner)mc.options).primept$solarSettings();
            // 0 tick 为当地 6:00，6000 tick 为正午。先取一天内余数，避免长存档损失精度。
            double solarTicks = solar.ticks(mc.level, levelState.worldPartialTicks);
            camera.putFloat((float)((solarTicks - 6000.0) * (2.0 * Math.PI / 24000.0)));
            camera.putInt(solar.latitude.get());
            camera.putInt(solar.longitude.get());
            camera.putInt(display.viewFog.get() ? 1 : 0);
            // 在借出附件前提交宿主此前录制的命令，保持同一队列的执行顺序。
            RenderSystem.getDevice().createCommandEncoder().submit();
            boolean drawn = gpu.frame(
                camera.rewind(), color.vkImage(), depth.vkImage(),
                atlas(net.minecraft.client.renderer.texture.TextureAtlas.LOCATION_BLOCKS),
                atlas(net.minecraft.client.renderer.texture.TextureAtlas.LOCATION_PARTICLES),
                atlas(net.minecraft.client.renderer.texture.TextureAtlas.LOCATION_ITEMS),
                gpu.physical ? VanillaMaterials.ticks(mc) : 0L, dynamic.bytes(), target.width,
                target.height, player, settings, mc.level.getMinSectionY(),
                mc.level.getMaxSectionY());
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
