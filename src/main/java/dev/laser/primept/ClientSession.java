package dev.laser.primept;

import com.mojang.blaze3d.pipeline.RenderTarget;
import com.mojang.blaze3d.systems.RenderSystem;
import com.mojang.renderpearl.api.textures.GpuTexture;
import com.mojang.renderpearl.backend.vulkan.VulkanGpuTexture;
import com.mojang.renderpearl.backend.vulkan.VulkanGpuTextureView;
import java.io.IOException;
import java.nio.file.*;
import java.util.List;
import java.util.Locale;
import java.util.function.Function;
import net.fabricmc.loader.api.FabricLoader;
import net.minecraft.client.Minecraft;
import net.minecraft.client.OptionInstance;
import net.minecraft.client.renderer.state.level.LevelRenderState;
import net.minecraft.network.chat.Component;
import net.minecraft.world.attribute.EnvironmentAttributes;
import net.minecraft.world.level.dimension.DimensionType;

public final class ClientSession {
    private static final org.slf4j.Logger LOG = org.slf4j.LoggerFactory.getLogger("prime_pt");
    private enum Mode { OFF, REALTIME_PT, REALTIME_RR, OFFLINE, VANILLA_RT }

    private static RenderSettings renderSettings(Minecraft mc) {
        return ((RenderSettings.Owner)mc.options).primept$renderSettings();
    }

    private static Mode selectedMode(RenderSettings settings) {
        if (!settings.enabled.get())
            return settings.vanillaRt.get() ? Mode.VANILLA_RT : Mode.OFF;
        if (settings.offline.get())
            return Mode.OFFLINE;
        return settings.dlss.get() && !settings.rrUnavailable ? Mode.REALTIME_RR : Mode.REALTIME_PT;
    }
    public enum DlssQuality {
        DLAA(0),
        QUALITY(1),
        BALANCED(2),
        PERFORMANCE(3),
        ULTRA_PERFORMANCE(4);
        final int sdkValue;
        DlssQuality(int sdkValue) {
            this.sdkValue = sdkValue;
        }
        String token() {
            return name().toLowerCase(Locale.ROOT);
        }
    }
    private static final Path DLSS_CONFIG =
        FabricLoader.getInstance().getConfigDir().resolve("prime-pt-dlss-quality.txt");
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
        "primept.settings.quality",
        OptionInstance.cachedConstantTooltip(
            Component.translatable("primept.settings.quality.tooltip")),
        (caption, value)
            -> Component.translatable("primept.value.quality." + value.token()),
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
    public static final OptionInstance<Boolean> OMM = autoOption("omm", "prime-pt-omm.txt");
    public static final OptionInstance<Boolean> SER = autoOption("ser", "prime-pt-ser.txt");
    private static OptionInstance<Boolean> autoOption(String key, String filename) {
        String name = "primept.settings." + key;
        Path path = FabricLoader.getInstance().getConfigDir().resolve(filename);
        boolean auto = true;
        try {
            if (Files.isRegularFile(path))
                auto = !Files.readString(path).trim().equalsIgnoreCase("off");
        } catch (IOException error) {
            LOG.warn("Cannot read {} setting", name, error);
        }
        return new OptionInstance<>(
            name, OptionInstance.cachedConstantTooltip(Component.translatable(name + ".tooltip")),
            (caption, enabled)
                -> Component.translatable(enabled ? "primept.value.auto" : "options.off"),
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
        "primept.settings.build_budget",
        OptionInstance.cachedConstantTooltip(
            Component.translatable("primept.settings.build_budget.tooltip")),
        (caption, value)
            -> Component.translatable("options.generic_value", caption, value),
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
    private static Mode liveMode;
    private static boolean snapshotActive;
    private static SnapshotAtlases snapshotAtlases;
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
        if (dynamic != null && !snapshotActive) {
            try {
                dynamic.extract(camera, ticks, particles, cameraState, playerState,
                                liveMode != Mode.OFFLINE);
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
        var settings = renderSettings(mc);
        var mode = selectedMode(settings);
        if (mode == Mode.OFF || failed)
            return false;
        if (mc.player == null || mc.level == null)
            return false;
        if (dynamic != null && dynamic.matches(mc))
            return true;
        snapshotActive = false;
        try {
            if (gpu == null) {
                var backend = ((dev.laser.primept.mixin.DeviceAccess)RenderSystem.getDevice())
                                  .primept$backend();
                if (!(backend instanceof
                      com.mojang.renderpearl.backend.vulkan.VulkanDevice device) ||
                    !HostTracing.enabled(device))
                    return false;
                boolean omm =
                    OMM.get() && device.vkDevice().getCapabilities().VK_EXT_opacity_micromap;
                boolean ser = SER.get() && HostTracing.serEnabled(device);
                if (mode == Mode.REALTIME_RR && !HostTracing.rrEnabled(device)) {
                    settings.rrUnavailable = true;
                    mode = Mode.REALTIME_PT;
                    LOG.info("DLSS RR unavailable on host device, using native PT");
                }
                boolean rr = mode == Mode.REALTIME_RR;
                gpu = new LiveNative(device, mode == Mode.VANILLA_RT, omm, ser, rr,
                                     settings.sampling(mode == Mode.REALTIME_PT || rr));
                liveMode = mode;
                batch = new TerrainBatch(mc);
            }
            // 先提交烘焙方块目录，再一次性安装实例模板。成功后才允许新一代进入提取。
            batch.update(mc, gpu, mc.player.blockPosition(), 0);
            var resources = new TerrainPacket(true);
            var next = new DynamicCapture(mc, resources);
            gpu.models(resources.bytes());
            dynamic = next;
            LOG.info("Prepared {} scene (opacity micromaps {}, shader execution reordering {})",
                     liveMode, gpu.omm ? "on" : "off", gpu.ser ? "on" : "off");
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

    // 复用渲染会话原有的串行入口，F2 读回期间不能换代、卸载 DLL 或向 App 转发区块事件。
    private static synchronized<T> T withSession(Function<LiveNative, T> action) {
        return action.apply(gpu);
    }

    private static boolean compatible(LiveNative session, Mode mode, RenderSettings settings) {
        return switch (mode) {
            case OFF -> false;
            case VANILLA_RT -> !session.physical;
            case OFFLINE ->
                session.physical &&
                    (session.sampling & ~RenderSettings.PRIMARY_SPLIT) == settings.sampling(false);
            case REALTIME_PT, REALTIME_RR ->
                session.physical &&session.rr == (mode == Mode.REALTIME_RR) &&
                    session.sampling == settings.sampling(true);
        };
    }

    /** 离线复用当前 PT 会话。暂存的实时专用设置在返回实时模式时才检查。 */
    static void selectionChanged(RenderSettings settings) {
        withSession(session -> {
            var selected = selectedMode(settings);
            if (session == null || !compatible(session, selected, settings)) {
                reset();
            } else if (liveMode != selected) {
                liveMode = selected;
                snapshotActive = false;
            }
            return null;
        });
    }

    /**
     * 原版 F2 在渲染线程发起读回时调用。成功返回配对 PNG 文件名，未启用 PT 或导出失败时
     * 返回 null，由原版自行命名截图。临时文件发布前不会覆盖已有 EXR。
     */
    public static String captureHdr(Path directory) {
        return withSession(session -> {
            if (session == null || !session.physical || Minecraft.getInstance().level == null)
                return null;
            try {
                RenderSystem.assertOnRenderThread();
                Files.createDirectories(directory);
                String time = net.minecraft.util.Util.getFilenameFormattedDateTime();
                Path temp = Files.createTempFile(directory, ".prime-pt-", ".exr");
                try {
                    session.saveExr(temp);
                    for (int i = 1;; i++) {
                        String base = i == 1 ? time : time + "_" + i;
                        if (Files.exists(directory.resolve(base + ".png")))
                            continue;
                        try {
                            Files.move(temp, directory.resolve(base + ".exr"));
                            return base + ".png";
                        } catch (FileAlreadyExistsException taken) {
                            // PNG 的异步写入可能尚未完成，同秒连拍也须保留每一对。
                        }
                    }
                } finally {
                    Files.deleteIfExists(temp);
                }
            } catch (Throwable error) {
                LOG.warn("Cannot save HDR screenshot", error);
                return null;
            }
        });
    }

    /** 游戏退出世界、切换维度或关闭显示时释放资源。 */
    public static synchronized void reset() {
        var previous = gpu;
        gpu = null;
        batch = null;
        dynamic = null;
        liveMode = null;
        snapshotActive = false;

        failed = false;
        try {
            if (previous != null)
                previous.close();
        } finally {
            releaseSnapshotAtlases();
        }
    }

    /** 世界切换结束当前快照并恢复持续更新。 */
    public static synchronized void worldChanged() {
        reset();
        var settings = renderSettings(Minecraft.getInstance());
        settings.rrUnavailable = false;
        settings.offline.set(false);
    }

    public static boolean hideSnapshotHands() {
        return snapshotActive;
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

    private static VulkanGpuTextureView atlas(net.minecraft.resources.Identifier id) {
        return (VulkanGpuTextureView)Minecraft.getInstance()
            .getTextureManager()
            .getTexture(id)
            .getTextureView();
    }

    private record SnapshotAtlases(List<GpuTexture> textures, List<VulkanGpuTextureView> views) {
        static SnapshotAtlases copy(VulkanGpuTextureView[] source) {
            var textures = new java.util.ArrayList<GpuTexture>(source.length);
            var views = new java.util.ArrayList<VulkanGpuTextureView>(source.length);
            var device = RenderSystem.getDevice();
            var encoder = device.createCommandEncoder();
            try {
                for (var view : source) {
                    var original = view.texture();
                    int w = original.getWidth(0), h = original.getHeight(0);
                    var picture = device.createTexture("Prime snapshot atlas",
                                                       GpuTexture.USAGE_COPY_DST |
                                                           GpuTexture.USAGE_TEXTURE_BINDING,
                                                       original.getFormat(), w, h, 1, 1);
                    textures.add(picture);
                    views.add((VulkanGpuTextureView)device.createTextureView(picture));
                    encoder.copyTextureToTexture(original, picture, 0, 0, 0, 0, 0, w, h);
                }
                encoder.submit();
                return new SnapshotAtlases(textures, views);
            } catch (RuntimeException | Error error) {
                new SnapshotAtlases(textures, views).close();
                throw error;
            }
        }

        void close() {
            for (var view : views)
                view.close();
            for (var texture : textures)
                texture.close();
        }
    }

    private static void releaseSnapshotAtlases() {
        if (snapshotAtlases != null) {
            snapshotAtlases.close();
            snapshotAtlases = null;
        }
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
            int settings = snapshotActive ? 0 : batch.update(mc, gpu, player, BUILD_BUDGET.get());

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
            camera.putInt(liveMode == Mode.OFFLINE ? 1 : 0).putFloat(display.exposureEv());
            var liveAtlases = new VulkanGpuTextureView[] {
                atlas(net.minecraft.client.renderer.texture.TextureAtlas.LOCATION_BLOCKS),
                atlas(net.minecraft.client.renderer.texture.TextureAtlas.LOCATION_PARTICLES),
                atlas(net.minecraft.client.renderer.texture.TextureAtlas.LOCATION_ITEMS)};
            var atlases = snapshotActive ? snapshotAtlases.views : List.of(liveAtlases);
            // 在借出附件前提交宿主此前录制的命令，保持同一队列的执行顺序。
            RenderSystem.getDevice().createCommandEncoder().submit();
            int drawn = gpu.frame(camera.rewind(), color.vkImage(), depth.vkImage(),
                                  atlases.get(0).vkImageView(), atlases.get(1).vkImageView(),
                                  atlases.get(2).vkImageView(),
                                  gpu.physical ? VanillaMaterials.ticks(mc) : 0L, dynamic.bytes(),
                                  target.width, target.height, player, settings,
                                  mc.level.getMinSectionY(), mc.level.getMaxSectionY());
            if (drawn == LiveNative.RR_UNAVAILABLE) {
                renderSettings(mc).rrUnavailable = true;
                reset();
                LOG.warn("DLSS RR unavailable at runtime, retrying with native PT");
                return;
            }
            if (drawn != 0) {
                if (drawn == 2 && !snapshotActive) {
                    releaseSnapshotAtlases();
                    snapshotAtlases = SnapshotAtlases.copy(liveAtlases);
                } else if (drawn == 1) {
                    releaseSnapshotAtlases();
                }
                snapshotActive = drawn == 2;
            }
            var connection = mc.getConnection();
            if (drawn != 0 && connection != null && mc.level.hasChunkAt(state.blockPos)) {
                var ready = connection.getPlayerCompiledSectionCallback();
                if (ready != null)
                    ready.run();
            }
        } catch (Throwable e) {
            fail(e);
        }
    }
}
