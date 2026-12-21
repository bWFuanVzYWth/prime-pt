package dev.laser.primept;

import com.mojang.blaze3d.pipeline.RenderTarget;
import com.mojang.blaze3d.systems.RenderSystem;
import com.mojang.renderpearl.api.textures.GpuTexture;
import com.mojang.renderpearl.backend.vulkan.VulkanGpuTexture;
import com.mojang.renderpearl.backend.vulkan.VulkanGpuTextureView;
import java.nio.file.*;
import java.util.List;
import java.util.function.Function;
import net.minecraft.client.Minecraft;
import net.minecraft.client.renderer.state.level.LevelRenderState;
import net.minecraft.network.chat.Component;
import net.minecraft.world.attribute.EnvironmentAttributes;
import net.minecraft.world.level.dimension.DimensionType;

public final class ClientSession {
    private static final org.slf4j.Logger LOG = org.slf4j.LoggerFactory.getLogger("prime_pt");
    private enum Mode { OFF, REALTIME_PT, REALTIME_RR, OFFLINE, VANILLA_RT }

    private static Mode selectedMode(PtSettings settings) {
        if (!settings.pathTracing.get())
            return settings.rayTracedVisibility.get() ? Mode.VANILLA_RT : Mode.OFF;
        if (settings.offlineSnapshot.get())
            return Mode.OFFLINE;
        return settings.dlssRr.get() && !settings.rrUnavailable ? Mode.REALTIME_RR
                                                                : Mode.REALTIME_PT;
    }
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
    /** 在宿主提取阶段借用已重置的场景，提交本帧动态物体和交互提示。 */
    public static synchronized void extract(net.minecraft.client.Camera camera, float ticks,
                                            LevelRenderState state) {
        if (dynamic != null && !snapshotActive) {
            try {
                dynamic.extract(camera, ticks, state, liveMode != Mode.OFFLINE);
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
        var settings = PtSettings.of(mc.options);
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
                boolean omm = settings.omm.get() &&
                              device.vkDevice().getCapabilities().VK_EXT_opacity_micromap;
                boolean ser = settings.ser.get() && HostTracing.serEnabled(device);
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
            if (liveMode == Mode.REALTIME_PT || liveMode == Mode.REALTIME_RR)
                LOG.info("primary_split={} specular_chain={} mesh_budget={} mesh_paused={}",
                         settings.primarySplit.get() ? "on" : "off",
                         settings.specularChain.get() ? "on" : "off", settings.meshBudget.get(),
                         settings.meshPaused.get() ? "on" : "off");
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

    // 按需读取实际会话；偏好与当前启用的管线可能不同。
    static String status(PtSettings settings) {
        return withSession(session -> {
            var mc = Minecraft.getInstance();
            var backend =
                ((dev.laser.primept.mixin.DeviceAccess)RenderSystem.getDevice()).primept$backend();
            var target = mc.gameRenderer.mainRenderTarget();
            String display = backend.getClass().getSimpleName() + " output=" + target.width + "x" +
                             target.height;
            String mesh = " view_distance=" + mc.options.getEffectiveRenderDistance() +
                          " mesh_budget=" + settings.meshBudget.get() +
                          " mesh_paused=" + settings.meshPaused.get();
            if (session == null) {
                String reason = failed                               ? "session_failed"
                                : selectedMode(settings) == Mode.OFF ? "disabled"
                                : !(backend instanceof
                                    com.mojang.renderpearl.backend.vulkan.VulkanDevice device)
                                    ? "requires_vulkan"
                                : !HostTracing.enabled(device) ? "rt_unavailable"
                                                               : "pending";
                return display + " VANILLA reason=" + reason + mesh;
            }
            String rr = liveMode == Mode.REALTIME_RR ? settings.dlssMode.get().token()
                        : liveMode == Mode.REALTIME_PT && settings.rrUnavailable ? "unavailable"
                                                                                 : "off";
            boolean offline = liveMode == Mode.OFFLINE;
            String integrator = !offline                     ? ""
                                : !settings.offlineVcm.get() ? " renderer=pt"
                                : session.rayQuery
                                    ? " renderer=vcm vcm_paths_limit=" + settings.vcmPaths()
                                    : " renderer=pt vcm=ray_query_unavailable";
            int spp = !offline && (session.sampling & PtSettings.PRIMARY_SPLIT) != 0 ? 2 : 1;
            int bounces = offline ? settings.offlineBounces.get() : settings.realtimeBounces.get();
            String samples = session.physical ? " spp=" + spp + " bounces=" + bounces : "";
            return display + " " + liveMode + " trace=" + session.traceSize() + " dlss_rr=" + rr +
                integrator + samples + " omm=" + session.omm + " ser=" + session.ser + mesh;
        });
    }

    private static boolean compatible(LiveNative session, Mode mode, PtSettings settings) {
        return switch (mode) {
            case OFF -> false;
            case VANILLA_RT -> !session.physical;
            case OFFLINE ->
                session.physical &&
                    (session.sampling & ~PtSettings.PRIMARY_SPLIT) == settings.sampling(false);
            case REALTIME_PT, REALTIME_RR ->
                session.physical &&session.rr == (mode == Mode.REALTIME_RR) &&
                    session.sampling == settings.sampling(true);
        };
    }

    /** 离线复用当前 PT 会话。暂存的实时专用设置在返回实时模式时才检查。 */
    static void selectionChanged(PtSettings settings) {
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
        var settings = PtSettings.of(Minecraft.getInstance().options);
        settings.rrUnavailable = false;
        settings.meshPaused.reset();
        settings.offlineSnapshot.reset();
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
            var settings = PtSettings.of(mc.options);
            int terrainSettings =
                snapshotActive ? 0 : batch.update(mc, gpu, player, settings.meshRequestLimit());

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
            camera.putInt(settings.dlssMode.get().sdkValue);
            camera.putFloat(settings.hueRecovery.get() / 100.0f);
            camera.putFloat(settings.saturationAdjustment.get() / 100.0f);
            camera.putInt(settings.bloom.get() ? 1 : 0);
            // 0 tick 为当地 6:00，6000 tick 为正午。先取一天内余数，避免长存档损失精度。
            double solarTicks = settings.solarClock.ticks(mc.level, levelState.worldPartialTicks);
            camera.putFloat((float)((solarTicks - 6000.0) * (2.0 * Math.PI / 24000.0)));
            camera.putInt(settings.latitude.get());
            camera.putInt(settings.solarLongitude.get());
            camera.putInt(settings.viewFog.get() ? 1 : 0);
            camera.putInt(liveMode == Mode.OFFLINE ? 1 : 0).putFloat(settings.exposureEv());
            camera.putInt(settings.realtimeBounces.get()).putInt(settings.offlineBounces.get());
            camera.putInt(settings.seamlessGlass.get() ? 1 : 0);
            camera.putInt(settings.offlineVcm.get() && gpu.rayQuery ? settings.vcmPaths() : 0);
            var liveAtlases = new VulkanGpuTextureView[] {
                atlas(net.minecraft.client.renderer.texture.TextureAtlas.LOCATION_BLOCKS),
                atlas(net.minecraft.client.renderer.texture.TextureAtlas.LOCATION_PARTICLES),
                atlas(net.minecraft.client.renderer.texture.TextureAtlas.LOCATION_ITEMS)};
            var atlases = snapshotActive ? snapshotAtlases.views : List.of(liveAtlases);
            // 在借出附件前提交宿主此前录制的命令，保持同一队列的执行顺序。
            RenderSystem.getDevice().createCommandEncoder().submit();
            int frameStatus = gpu.frame(
                camera.rewind(), color.vkImage(), depth.vkImage(), atlases.get(0).vkImageView(),
                atlases.get(1).vkImageView(), atlases.get(2).vkImageView(),
                gpu.physical ? VanillaMaterials.ticks(mc) : 0L, dynamic.bytes(), target.width,
                target.height, player, terrainSettings, mc.level.getMinSectionY(),
                mc.level.getMaxSectionY());
            if (frameStatus == LiveNative.RR_UNAVAILABLE) {
                settings.rrUnavailable = true;
                reset();
                LOG.warn("DLSS RR unavailable at runtime, retrying with native PT");
                return;
            }
            if (frameStatus > 0) {
                if (frameStatus == LiveNative.FRAME_SNAPSHOT && !snapshotActive) {
                    releaseSnapshotAtlases();
                    snapshotAtlases = SnapshotAtlases.copy(liveAtlases);
                    if (settings.offlineVcm.get() && !gpu.rayQuery)
                        LOG.warn("VCM requires VK_KHR_ray_query, using offline PT");
                } else if (frameStatus == LiveNative.FRAME_LIVE) {
                    releaseSnapshotAtlases();
                }
                snapshotActive = frameStatus == LiveNative.FRAME_SNAPSHOT;
            }
            var connection = mc.getConnection();
            if (frameStatus > 0 && connection != null && mc.level.hasChunkAt(state.blockPos)) {
                var ready = connection.getPlayerCompiledSectionCallback();
                if (ready != null)
                    ready.run();
            }
        } catch (Throwable e) {
            fail(e);
        }
    }
}
