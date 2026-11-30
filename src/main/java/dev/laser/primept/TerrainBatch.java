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
    private int width = 4;
    private long previousEnd;
    private long previousStart;
    private long allowance = 1_200_000;
    private boolean didWork;
    private long waveCost = 1_000_000;

    void close() {
        workers.close();
    }

    private SectionSnapshot snapshot;
    private GpuTexture texture;

    private final TerrainPacket update = new TerrainPacket(true);

    void update(Minecraft mc, LiveNative gpu, BlockPos player) throws Throwable {
        long start = System.nanoTime();
        long outside = previousEnd == 0 ? 2_000_000 : start - previousEnd;
        // 当慢帧约占 4% 时收支平衡。重载或重建后的慢帧会迅速收紧后续几轮。
        if (didWork) {
            boolean late = start - previousStart > 8_000_000;
            allowance = Math.clamp(allowance + (late ? -96_000 : 4_000), 250_000, 2_000_000);
        }
        previousStart = start;
        didWork = false;
        long budget = Math.clamp(5_000_000 - outside, 250_000, allowance);
        long deadline = start + budget;
        do {
            if (!advance(mc, gpu, player, deadline))
                break;
            didWork = true;
        } while (System.nanoTime() + waveCost < deadline);
        previousEnd = System.nanoTime();
    }

    private boolean advance(Minecraft mc, LiveNative gpu, BlockPos player, long deadline)
        throws Throwable {
        long began = System.nanoTime();
        long budget = Math.max(0L, deadline - began);
        var nextTexture =
            mc.getTextureManager().getTexture(TextureAtlas.LOCATION_BLOCKS).getTexture();
        int radius = mc.options.biomeBlendRadius().get();
        boolean reload = snapshot == null ||
                         snapshot.models != mc.getModelManager().getBlockStateModelSet() ||
                         texture != nextTexture;
        boolean leaves = mc.options.cutoutLeaves().get();
        var origin = gpu.origin;
        long changes = gpu.plan(
            player,
            (mc.options.getEffectiveRenderDistance() << 8) | (radius << 1) | (leaves ? 1 : 0),
            reload, mc.level.getMinSectionY(), mc.level.getMaxSectionY(), deadline);
        if (changes == 0 && !reload) {
            didWork |= System.nanoTime() - deadline >= 0;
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
        int remainingAt = update.size();
        update.integer(0);
        update.integer(0);
        if (missing != 0)
            changes = 0;
        long empty = 0;
        if (reload) {
            snapshot = new SectionSnapshot(mc);
            texture = nextTexture;
            update.integer(texture.getWidth(0));
            update.integer(texture.getHeight(0));
        } else
            update.integer(0);
        snapshot.newStates.clear();
        snapshot.newParts.clear();
        snapshot.newFaces.clear();
        if (reload) {
            snapshot.prepareCatalog();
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
        while (changes != 0 && jobs.size() < width) {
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
        update.patch(remainingAt, (int)changes);
        update.patch(remainingAt + 4, (int)(changes >>> 32));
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
        long elapsed = System.nanoTime() - began;
        if (!reload) {
            waveCost = (waveCost + elapsed) / 2;
            if (!jobs.isEmpty() && (elapsed > budget || jobs.size() == width)) {
                width = Math.clamp(
                    Math.round(jobs.size() * Math.clamp((double)budget / elapsed, 0.25, 2)), 1, 64);
            }
        }
        return true;
    }
}
