package dev.laser.primept;

import com.mojang.renderpearl.api.textures.GpuTexture;
import java.util.ArrayList;
import java.util.concurrent.Callable;
import java.util.concurrent.ForkJoinPool;
import net.minecraft.client.Minecraft;
import net.minecraft.client.renderer.texture.TextureAtlas;
import net.minecraft.core.BlockPos;
import net.minecraft.core.SectionPos;
import net.minecraft.world.level.chunk.LevelChunk;
import net.minecraft.world.level.chunk.status.ChunkStatus;

/** 一个会话独占捕获线程池。客户端线程固定 FULL 邻域，同步收齐本轮结果后才向 Rust 交接。 */
final class TerrainBatch {
    private final ForkJoinPool workers =
        new ForkJoinPool(Runtime.getRuntime().availableProcessors());
    void close() {
        workers.close();
    }

    private SectionSnapshot snapshot;
    private GpuTexture texture;
    private GpuTexture itemTexture;

    private final TerrainPacket update = new TerrainPacket(true);

    // 一个 virtual section 约为 4×4×4 个 Minecraft section；一次请求处理其中的全部脏槽。
    int update(Minecraft mc, LiveNative gpu, BlockPos player, int budget) throws Throwable {
        var nextTexture =
            mc.getTextureManager().getTexture(TextureAtlas.LOCATION_BLOCKS).getTexture();
        boolean reload =
            snapshot == null || snapshot.models != mc.getModelManager().getBlockStateModelSet() ||
            texture != nextTexture ||
            (gpu.physical &&
             itemTexture != VanillaMaterials.atlas(mc, TextureAtlas.LOCATION_ITEMS).getTexture());
        int radius = mc.options.biomeBlendRadius().get();
        boolean leaves = mc.options.cutoutLeaves().get();
        int settings =
            (mc.options.getEffectiveRenderDistance() << 8) | (radius << 1) | (leaves ? 1 : 0);
        if (reload)
            advance(mc, gpu, player, settings, true);
        for (int issued = 0; issued < budget; issued++) {
            if (!advance(mc, gpu, player, settings, false))
                break;
        }
        // 由 frame 将静态覆盖与这一帧的动态实例一起发布。
        return settings;
    }

    private boolean advance(Minecraft mc, LiveNative gpu, BlockPos player, int settings,
                            boolean reload) throws Throwable {
        int radius = (settings & 0xff) >> 1;
        boolean leaves = (settings & 1) != 0;
        var origin = gpu.origin;
        long changes = gpu.plan(player, settings, reload, mc.level.getMinSectionY(),
                                mc.level.getMaxSectionY(), !reload);
        if (changes == 0 && !reload) {
            return false;
        }
        int x = origin.getInt(0), y = origin.getInt(4), z = origin.getInt(8);
        // FULL 列的 section 数组覆盖整个维度高度。36 列齐备即可证明 6³ 邻域完整。
        LevelChunk[] columns = new LevelChunk[36];
        long missing = 0;
        if (changes != 0) {
            for (int dz = 0; dz < 6; dz++)
                for (int dx = 0; dx < 6; dx++)
                    if ((columns[dz * 6 + dx] = mc.level.getChunkSource().getChunk(
                             x + dx - 1, z + dz - 1, ChunkStatus.FULL, false)) == null)
                        missing |= 1L << (dz * 6 + dx);
        }
        update.clear();
        update.integer((int)missing);
        update.integer((int)(missing >>> 32));
        // 捕获请求覆盖的全部槽，本次响应没有待续的 section。
        update.integer(0);
        update.integer(0);
        if (missing != 0)
            changes = 0;
        long empty = 0;
        if (reload) {
            snapshot = new SectionSnapshot(mc);
            if (gpu.physical)
                itemTexture = VanillaMaterials.atlas(mc, TextureAtlas.LOCATION_ITEMS).getTexture();
            texture = mc.getTextureManager().getTexture(TextureAtlas.LOCATION_BLOCKS).getTexture();
            update.integer(texture.getWidth(0));
            update.integer(texture.getHeight(0));
        } else
            update.integer(0);
        snapshot.newStates.clear();
        snapshot.newParts.clear();
        snapshot.newFaces.clear();
        if (reload) {
            snapshot.prepareCatalog();
            if (gpu.physical)
                VanillaMaterials.capture(mc, gpu);
            if (gpu.omm) {
                var sprites = new TerrainPacket(true);
                OpacitySprites.capture(mc, sprites);
                gpu.opacity(texture.getWidth(0), texture.getHeight(0), sprites.bytes());
            }
        }
        var jobs = new ArrayList<Callable<Void>>();
        int min = mc.level.getMinSectionY(), max = mc.level.getMaxSectionY();
        var biomes = mc.level.getBiomeManager();
        long selected = 0;
        while (changes != 0) {
            int slot = Long.numberOfTrailingZeros(changes);
            changes &= changes - 1;
            int dx = slot & 3, dz = (slot >> 2) & 3, py = y + (slot >> 4);
            if (py < min || py > max ||
                columns[7 + dx + 6 * dz].getSection(py - min).hasOnlyAir()) {
                empty |= 1L << slot;
                continue;
            }
            selected |= 1L << slot;
            var pos = SectionPos.of(x + dx, py, z + dz);
            jobs.add(() -> {
                snapshot.capture(columns, slot, min, max, pos, biomes, radius, leaves);
                return null;
            });
        }
        if (jobs.size() == 1)
            jobs.getFirst().call();
        else if (!jobs.isEmpty()) {
            for (var done : workers.invokeAll(jobs))
                done.get();
        }
        update.integer(snapshot.newStates.size());
        update.append(snapshot.newStates.bytes());
        update.integer(snapshot.newParts.size());
        update.append(snapshot.newParts.bytes());
        update.integer(snapshot.newFaces.size());
        update.append(snapshot.newFaces.bytes());
        while (empty != 0) {
            update.integer(Long.numberOfTrailingZeros(empty));
            update.integer(0);
            empty &= empty - 1;
        }
        while (selected != 0) {
            int slot = Long.numberOfTrailingZeros(selected);
            selected &= selected - 1;
            update.append(snapshot.slots[slot].packet.bytes());
        }
        gpu.sections(update.bytes());
        return true;
    }
}
