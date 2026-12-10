package dev.laser.primept;

import com.mojang.blaze3d.platform.NativeImage;
import com.mojang.blaze3d.systems.RenderSystem;
import com.mojang.blaze3d.vertex.MeshData;
import com.mojang.renderpearl.api.GpuFormat;
import com.mojang.renderpearl.api.buffers.GpuBuffer;
import com.mojang.renderpearl.api.textures.GpuTexture;
import java.util.ArrayList;
import java.util.IdentityHashMap;
import java.util.List;
import java.util.WeakHashMap;
import net.minecraft.client.Camera;
import net.minecraft.client.Minecraft;
import net.minecraft.client.renderer.StagedVertexBuffer;
import net.minecraft.client.renderer.rendertype.PreparedRenderType;
import net.minecraft.client.renderer.rendertype.RenderType;
import net.minecraft.client.renderer.state.level.CameraRenderState;
import net.minecraft.client.renderer.texture.TextureAtlas;
import net.minecraft.resources.Identifier;

/** 将原版提交的展示物、文字和光柱网格交给光追场景。 */
public final class WorldFeatures {
    public interface Renderer {
        void primept$collectFeatures(Camera camera, CameraRenderState state, float ticks);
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

    private static final int CUTOUT = 1, BLEND = 2, EMISSIVE = 4, NO_SHADOW = 8, BEAM = 16;
    private static WorldFeatures active;
    private record Material(int texture, int flags, int topology) {}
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

    void capture(Minecraft mc, Camera camera, CameraRenderState state, float ticks,
                 TerrainPacket out) {
        draws.clear();
        slots.clear();
        textures.clear();
        meshes.clear();
        count = 0;
        active = this;
        try {
            ((Renderer)mc.levelRenderer).primept$collectFeatures(camera, state, ticks);
        } finally {
            active = null;
            luminousText = false;
        }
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
                        var data = mapped.data().order(java.nio.ByteOrder.LITTLE_ENDIAN);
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
            pipeline.contains("outline") || pipeline.contains("crumbling"))
            return;
        int topology = switch (type.primitiveTopology().name()) {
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
        int texture = -1;
        for (var binding : prepared.textures()) {
            if (binding.name().equals("Sampler0")) {
                texture = active.texture(binding.textureView().texture());
                break;
            }
        }
        if (texture != Integer.MIN_VALUE)
            active.draws.put(draw, new Material(texture, flags, topology));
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
        int flags = material.flags;
        if (active.luminousText && (flags & NO_SHADOW) != 0)
            flags |= EMISSIVE;
        var out = active.meshes;
        out.integer(material.texture);
        out.integer(flags);
        out.integer(material.topology);
        out.integer(state.vertexCount());
        out.integer(format.getVertexSize());
        out.integer(position.offset());
        out.integer(color == null ? -1 : color.offset());
        out.integer(uv == null ? -1 : uv.offset());
        var vertices = data.vertexBuffer().duplicate();
        vertices.limit(vertices.position() + state.vertexCount() * format.getVertexSize());
        out.append(vertices);
        active.count++;
    }
}
