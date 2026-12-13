package dev.laser.primept;

import com.mojang.blaze3d.platform.NativeImage;
import com.mojang.blaze3d.systems.RenderSystem;
import com.mojang.blaze3d.vertex.MeshData;
import com.mojang.renderpearl.api.GpuFormat;
import com.mojang.renderpearl.api.buffers.GpuBuffer;
import com.mojang.renderpearl.api.textures.GpuTexture;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.util.ArrayList;
import java.util.IdentityHashMap;
import java.util.List;
import java.util.WeakHashMap;
import net.minecraft.client.Camera;
import net.minecraft.client.Minecraft;
import net.minecraft.client.renderer.StagedVertexBuffer;
import net.minecraft.client.renderer.entity.ExperienceOrbRenderer;
import net.minecraft.client.renderer.rendertype.PreparedRenderType;
import net.minecraft.client.renderer.rendertype.RenderType;
import net.minecraft.client.renderer.state.level.LevelRenderState;
import net.minecraft.client.renderer.texture.TextureAtlas;
import net.minecraft.resources.Identifier;
import net.minecraft.world.phys.Vec3;

/** 将原版的动态实体、展示物和方块交互提示交给光追场景。 */
public final class WorldFeatures {
    public interface Renderer {
        /** 消费本帧实体状态并补齐方块实体，提交的网格在本次调用内复制。 */
        void primept$collectFeatures(Camera camera, LevelRenderState state, float ticks);
    }

    public interface TextureSource {
        long primept$revision();
        void primept$written();
        NativeImage primept$pixels();
        void primept$pixels(NativeImage pixels);
        Identifier primept$resource();
        void primept$resource(Identifier id);
    }

    public interface Pages {
        void primept$finish();
        void primept$drain();
    }

    private static final int CUTOUT = 1, BLEND = 2, EMISSIVE = 4, NO_SHADOW = 8, BEAM = 16,
                             REPEAT = 32;
    private static WorldFeatures active;
    private record Material(int texture, int flags, int topology, boolean cracks) {}
    private record Pixels(long revision, int width, int height, int[] rgba) {}
    private final IdentityHashMap<StagedVertexBuffer.Draw, Material> draws =
        new IdentityHashMap<>();
    private final IdentityHashMap<net.minecraft.client.resources.model.geometry.BakedQuad, Boolean>
        capturedItems = new IdentityHashMap<>();
    private final IdentityHashMap<GpuTexture, Integer> slots = new IdentityHashMap<>();
    private final WeakHashMap<GpuTexture, Pixels> cache = new WeakHashMap<>();
    private final List<GpuTexture> textures = new ArrayList<>();
    private final TerrainPacket meshes = new TerrainPacket();
    private int count;
    private double pixelScale;
    private boolean luminousText;
    private boolean reported;

    public static boolean active() {
        return active != null;
    }

    void beginFrame() {
        capturedItems.clear();
    }
    void markItem(net.minecraft.client.resources.model.geometry.ItemQuads item) {
        for (var quad : item.all())
            capturedItems.put(quad, true);
    }
    public static boolean capturedItem(
        List<net.minecraft.client.resources.model.geometry.BakedQuad> quads) {
        return active != null && !quads.isEmpty() &&
            quads.stream().allMatch(active.capturedItems::containsKey);
    }

    public static void text(boolean luminous) {
        if (active != null)
            active.luminousText = luminous;
    }

    void capture(Minecraft mc, Camera camera, LevelRenderState state, float ticks,
                 TerrainPacket out) {
        draws.clear();
        slots.clear();
        textures.clear();
        meshes.clear();
        count = 0;
        // 视线垂直方向上每像素对应的半宽，按端点距离缩放。
        int height = mc.gameRenderer.mainRenderTarget().height;
        pixelScale =
            1.0 / Math.max(1.0, height * Math.abs(state.cameraRenderState.projectionMatrix.m11()));
        active = this;
        try {
            ((Renderer)mc.levelRenderer).primept$collectFeatures(camera, state, ticks);
        } finally {
            active = null;
            luminousText = false;
        }
        if (state.blockOutlineRenderState != null)
            outline(state);
        if (count == 0)
            return;
        out.integer(textures.size());
        out.integer(count);
        for (var texture : textures) {
            var pixels = pixels(texture);
            out.integer(pixels.width);
            out.integer(pixels.height);
            out.words(pixels.rgba);
        }
        out.append(meshes.bytes());
        if (!reported) {
            org.slf4j.LoggerFactory.getLogger("prime_pt")
                .info("Captured {} world feature meshes with {} texture snapshots", count,
                      textures.size());
            reported = true;
        }
    }

    // 选框与世界共用深度测试。沿视线稍微前移，以免被目标自身遮住。
    private void outline(LevelRenderState state) {
        var outline = state.blockOutlineRenderState;
        var camera = state.cameraRenderState;
        var origin = Vec3.atLowerCornerOf(outline.pos()).subtract(camera.pos);
        outline.shape().forAllEdges((x0, y0, z0, x1, y1, z1) -> {
            var start = origin.add(x0, y0, z0);
            var end = origin.add(x1, y1, z1);
            ribbon(start, end, outline.highContrast() ? 6 : 2.5, 0xff000000, NO_SHADOW, 0.998);
            if (outline.highContrast())
                ribbon(start, end, 2.5, 0xffe1ff57, NO_SHADOW | EMISSIVE, 0.997);
        });
    }

    // 26.3 的 BufferBuilder 把 LINES 的两个端点写成 A,A,B,B。原版鱼线走这条路径。
    private void lines(MeshData mesh) {
        var state = mesh.drawState();
        var format = state.format();
        var width = format.getElement("LineWidth");
        var color = format.getElement("Color");
        if (width == null || color == null)
            return;
        var data = mesh.vertexBuffer().duplicate().order(ByteOrder.LITTLE_ENDIAN);
        int stride = format.getVertexSize();
        for (int i = 0; i + 3 < state.vertexCount(); i += 4) {
            int at = data.position() + i * stride;
            int pos = at + format.getElement("Position").offset();
            ribbon(point(data, pos), point(data, pos + 2 * stride),
                   data.getFloat(at + width.offset()), data.getInt(at + color.offset()), NO_SHADOW,
                   1);
        }
    }

    private static Vec3 point(ByteBuffer data, int offset) {
        return new Vec3(data.getFloat(offset), data.getFloat(offset + 4),
                        data.getFloat(offset + 8));
    }

    private void ribbon(Vec3 start, Vec3 end, double pixels, int color, int flags, double bias) {
        var cross = start.cross(end);
        if (cross.lengthSqr() < 1e-12 || pixels <= 0)
            return;
        var width = cross.normalize().scale(pixelScale * pixels);
        var a = width.scale(start.length());
        var b = width.scale(end.length());
        header(-1, flags, 4, 4, 16, 0, 12, -1);
        corner(start.add(a), color, bias);
        corner(end.add(b), color, bias);
        corner(end.subtract(b), color, bias);
        corner(start.subtract(a), color, bias);
    }

    private void corner(Vec3 p, int color, double bias) {
        meshes.scalar((float)(p.x * bias));
        meshes.scalar((float)(p.y * bias));
        meshes.scalar((float)(p.z * bias));
        meshes.integer(color);
    }

    private void header(int texture, int flags, int topology, int vertices, int stride,
                        int position, int color, int uv) {
        meshes.integer(texture);
        meshes.integer(flags);
        meshes.integer(topology);
        meshes.integer(vertices);
        meshes.integer(stride);
        meshes.integer(position);
        meshes.integer(color);
        meshes.integer(uv);
        count++;
    }

    private Pixels pixels(GpuTexture texture) {
        var source = (TextureSource)texture;
        var old = cache.get(texture);
        long revision = source.primept$revision();
        if (old != null && old.revision == revision)
            return old;
        int w = texture.getWidth(0), h = texture.getHeight(0);
        int length = Math.multiplyExact(w, h);
        int[] colors;
        var nativeImage = source.primept$pixels();
        if (nativeImage != null) {
            colors = nativeImage.getPixelsABGR();
        } else if ((texture.usage() & GpuTexture.USAGE_COPY_SRC) == 0) {
            var id = source.primept$resource();
            var resource =
                Minecraft.getInstance().getResourceManager().getResource(id).orElseThrow();
            try (var data = resource.open(); var image = NativeImage.read(data)) {
                if (image.getWidth() != w || image.getHeight() != h)
                    throw new IllegalStateException(
                        "Feature texture size changed during capture: " + id);
                colors = image.getPixelsABGR();
            } catch (java.io.IOException error) {
                throw new java.io.UncheckedIOException(error);
            }
        } else {
            int stride = texture.getFormat() == GpuFormat.R8_UNORM ? 1 : 4;
            colors = new int[length];
            var device = RenderSystem.getDevice();
            try (var staging = device.createBuffer(
                     ()
                         -> "Prime feature texture",
                     GpuBuffer.USAGE_COPY_DST | GpuBuffer.USAGE_MAP_READ, (long)length * stride)) {
                var encoder = device.createCommandEncoder();
                encoder.copyTextureToBuffer(texture, staging, 0, () -> {}, 0);
                try (var fence = encoder.createFence()) {
                    encoder.submit();
                    if (!fence.awaitCompletion(Long.MAX_VALUE))
                        throw new IllegalStateException("Cannot read feature texture");
                    try (var mapped = staging.map(true, false)) {
                        var data = mapped.data().order(ByteOrder.LITTLE_ENDIAN);
                        for (int i = 0; i < length; ++i)
                            colors[i] = stride == 1 ? 0x00ffffff | ((data.get() & 255) << 24)
                                                    : data.getInt();
                    }
                }
            }
        }
        var result = new Pixels(revision, w, h, colors);
        cache.put(texture, result);
        return result;
    }

    private int texture(GpuTexture texture) {
        if (texture == null)
            return -1;
        var manager = Minecraft.getInstance().getTextureManager();
        if (texture == manager.getTexture(TextureAtlas.LOCATION_BLOCKS).getTexture())
            return -2;
        if (texture == manager.getTexture(TextureAtlas.LOCATION_ITEMS).getTexture())
            return -3;
        var source = (TextureSource)texture;
        if ((texture.usage() & GpuTexture.USAGE_COPY_SRC) == 0 && source.primept$pixels() == null &&
            source.primept$resource() == null)
            return Integer.MIN_VALUE;
        if (texture.getFormat() != GpuFormat.RGBA8_UNORM &&
            texture.getFormat() != GpuFormat.R8_UNORM)
            return Integer.MIN_VALUE;
        return slots.computeIfAbsent(texture, t -> {
            textures.add(t);
            return textures.size() - 1;
        });
    }

    public static void material(StagedVertexBuffer.Draw draw, RenderType type,
                                PreparedRenderType prepared) {
        if (active == null || type.isOutline())
            return;
        String pipeline = type.pipeline().getLocation().getPath();
        if (pipeline.contains("glint") || pipeline.contains("shadow") ||
            pipeline.contains("outline"))
            return;
        int topology = switch (type.primitiveTopology().name()) {
            case "LINES" -> 2;
            case "QUADS" -> 4;
            case "TRIANGLES" -> 3;
            case "TRIANGLE_STRIP" -> 5;
            case "TRIANGLE_FAN" -> 6;
            default -> 0;
        };
        if (topology == 0)
            return;
        int flags = type.hasBlending() ? BLEND
                    : type.pipeline().getShaderDefines().values().containsKey("ALPHA_CUTOUT")
                        ? CUTOUT
                        : 0;
        if (pipeline.startsWith("pipeline/text"))
            flags = CUTOUT | NO_SHADOW;
        if (pipeline.startsWith("pipeline/beacon_beam"))
            flags = BLEND | EMISSIVE | NO_SHADOW | BEAM;
        if (pipeline.contains("emissive") || pipeline.contains("eyes"))
            flags |= EMISSIVE;
        // 经验球朝向相机，保持自身可见，避免把这张面片当作可投影的区域光。
        if (type == ExperienceOrbRenderer.RENDER_TYPE)
            flags |= EMISSIVE | NO_SHADOW;
        boolean cracks = pipeline.contains("crumbling");
        if (cracks)
            // 原版按面投影到 [-1, 0] 或 [0, 1]，插值后再重复取样。
            flags = CUTOUT | NO_SHADOW | REPEAT;
        int texture = -1;
        for (var binding : prepared.textures()) {
            if (binding.name().equals("Sampler0")) {
                texture = active.texture(binding.textureView().texture());
                break;
            }
        }
        if (texture != Integer.MIN_VALUE)
            active.draws.put(draw, new Material(texture, flags, topology, cracks));
    }

    public static void mesh(StagedVertexBuffer.Draw draw, MeshData data) {
        if (active == null)
            return;
        var material = active.draws.get(draw);
        var state = data.drawState();
        if (material == null || state.vertexCount() == 0)
            return;
        var format = state.format();
        var position = format.getElement("Position");
        var color = format.getElement("Color");
        var uv = format.getElement("UV0");
        if (position == null)
            return;
        if (material.topology == 2) {
            active.lines(data);
            return;
        }
        int flags = material.flags;
        if (active.luminousText && (flags & NO_SHADOW) != 0)
            flags |= EMISSIVE;
        active.header(material.texture, flags, material.topology, state.vertexCount(),
                      format.getVertexSize(), position.offset(),
                      color == null ? -1 : color.offset(), uv == null ? -1 : uv.offset());
        var vertices = data.vertexBuffer().duplicate();
        vertices.limit(vertices.position() + state.vertexCount() * format.getVertexSize());
        int start = active.meshes.size();
        active.meshes.append(vertices);
        if (material.cracks) {
            // 原版用栅格深度偏移，光追只移动自己的副本，保持裂纹 UV 与原模型投影一致。
            var copy = active.meshes.bytes().order(ByteOrder.LITTLE_ENDIAN);
            for (int i = start; i < copy.limit(); i += format.getVertexSize()) {
                for (int axis = 0; axis < 12; axis += 4) {
                    int at = i + position.offset() + axis;
                    copy.putFloat(at, copy.getFloat(at) * 0.9995f);
                }
            }
        }
    }
}
