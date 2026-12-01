package dev.laser.primept.bench;

import static java.lang.foreign.ValueLayout.*;

import java.io.IOException;
import java.lang.foreign.*;
import java.lang.invoke.MethodHandle;
import java.nio.file.*;
import java.util.ArrayList;
import java.util.SplittableRandom;
import net.minecraft.client.Minecraft;
import net.minecraft.core.BlockPos;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.chunk.LevelChunk;

/** 单次基准由其原生会话独占，只在渲染线程记录观测值。 */
public final class UploadBench {
    /** 基准版会话借出自己的夹具，避免在多个会话间共享计数器。 */
    public interface Owner {
        /** 返回本会话的上传测量。 */
        UploadBench uploadBench();
    }
    private record Frame(int published, long capture, long nativeFrame, long[] stages, long rawCopy,
                         long rawBytes, long gap) {}
    private final ArrayList<Frame> frames = new ArrayList<>();
    private final LevelChunk[] columns = new LevelChunk[16 * 16];
    private final LevelChunk air;
    private final int bx, by, bz;
    private final BlockPos center;
    private final MethodHandle visible, verify;
    private final MemorySegment app, timing;
    private final long seed = Long.getLong("primept.benchSeed", 227);
    private long[] stages;
    private long rawCopy, rawBytes;
    private long stones, requested, start, frameStart, captureEnd, drawStart, drawTime, drain,
        finish;
    private int warmFrames, count;
    private boolean saved;

    /** 在正式捕获前填充原版区块容器，预热和创建输入的时间不计入测量。 */
    public UploadBench(Arena arena, Path dll, MemorySegment app) throws Throwable {
        this.app = app;
        timing = arena.allocate(JAVA_LONG, 14);
        var library = SymbolLookup.libraryLookup(dll, arena);
        var linker = Linker.nativeLinker();
        var domain = linker.downcallHandle(
            library.findOrThrow("prime_bench_domain"),
            FunctionDescriptor.of(JAVA_INT, ADDRESS, JAVA_INT, JAVA_INT, JAVA_INT));
        visible =
            linker.downcallHandle(library.findOrThrow("prime_bench_visible"),
                                  FunctionDescriptor.of(JAVA_INT, ADDRESS, JAVA_INT, ADDRESS));
        verify = linker.downcallHandle(
            library.findOrThrow("prime_bench_verify_capture"),
            FunctionDescriptor.of(JAVA_INT, ADDRESS, ADDRESS, JAVA_INT, ADDRESS, JAVA_INT));
        var mc = Minecraft.getInstance();
        bx = by = bz = 0;
        if (mc.level.getMinSectionY() > 0 || mc.level.getMaxSectionY() < 15)
            throw new IllegalArgumentException("benchmark needs overworld height");
        center = new BlockPos((bx + 2) * 64, (by + 2) * 64, (bz + 2) * 64);
        if ((int)domain.invokeExact(app, bx, by, bz) != 0)
            throw new IOException("invalid domain");
        var random = new SplittableRandom(seed);
        var stone = Blocks.STONE.defaultBlockState();
        air = new LevelChunk(mc.level, new ChunkPos(bx * 4 - 1, bz * 4 - 1));
        for (int cz = 0; cz < 16; cz++)
            for (int cx = 0; cx < 16; cx++) {
                var chunk = new LevelChunk(mc.level, new ChunkPos(bx * 4 + cx, bz * 4 + cz));
                columns[cz * 16 + cx] = chunk;
                for (int sy = 0; sy < 16; sy++) {
                    var section = chunk.getSection(by * 4 + sy - mc.level.getMinSectionY());
                    for (int y = 0; y < 16; y++)
                        for (int z = 0; z < 16; z += 4) {
                            long bits = random.nextLong();
                            stones += Long.bitCount(bits);
                            while (bits != 0) {
                                int bit = Long.numberOfTrailingZeros(bits);
                                section.setBlockState(bit & 15, y, z + (bit >> 4), stone, false);
                                bits &= bits - 1;
                            }
                        }
                }
            }
    }

    /** 固定规划原点，不受隔离宿主玩家下落等事件影响。 */
    public BlockPos center() {
        return center;
    }
    /** 域外一圈也使用原版的空 section，内部共享真实相邻列。 */
    public LevelChunk column(int x, int z) {
        x -= bx * 4;
        z -= bz * 4;
        return x >= 0 && x < 16 && z >= 0 && z < 16 ? columns[z * 16 + x] : air;
    }
    /** 校验完整槽掩码、请求位置和唯一性。 */
    public void request(int x, int y, int z, long mask) {
        if (mask == 0)
            return;
        x -= bx * 4;
        y -= by * 4;
        z -= bz * 4;
        if (mask != -1L || ((x | y | z) & ~12) != 0)
            throw new IllegalStateException("unexpected section request");
        long bit = 1L << ((y / 4) * 16 + (z / 4) * 4 + x / 4);
        if ((requested & bit) != 0)
            throw new IllegalStateException("duplicate section request");
        requested |= bit;
    }
    /** 三次成功绘制使着色管线与图集初始化处于计时区间之外。 */
    public boolean loading() {
        return warmFrames >= 3 && !saved;
    }
    /** 帧间隔覆盖上次进入捕获至本次进入捕获，包含最后一帧。 */
    public void beginFrame() throws IOException {
        if (!loading())
            return;
        long now = System.nanoTime();
        if (start == 0)
            start = now;
        if (frameStart != 0)
            frames.add(new Frame(count, captureEnd - frameStart, drawTime, stages, rawCopy,
                                 rawBytes, now - frameStart));
        if (finish != 0) {
            if (requested != -1L)
                throw new IllegalStateException("incomplete capture set");
            var lines = new ArrayList<String>();
            lines.add("seed\tstones\tvisible\ttotal_ns\tdrain_ns");
            lines.add(seed + "\t" + stones + "\t" + count + "\t" + (finish - start) + "\t" + drain);
            lines.add(String.join("\t", "visible", "capture_ns", "native_frame_ns",
                                  "host_upload_ns", "mesh_peak_ns", "merge_peak_ns",
                                  "assemble_peak_ns", "material_peak_ns", "batch_ns",
                                  "fence_wait_ns", "decode_peak_ns", "route_peak_ns",
                                  "encode_peak_ns", "concat_peak_ns", "quads", "groups",
                                  "attribute_bytes", "raw_copy_ns", "packet_bytes", "gap_ns"));
            for (var f : frames)
                lines.add(f.published + "\t" + f.capture + "\t" + f.nativeFrame + "\t" +
                          java.util.Arrays.stream(f.stages)
                              .mapToObj(Long::toString)
                              .collect(java.util.stream.Collectors.joining("\t")) +
                          "\t" + f.rawCopy + "\t" + f.rawBytes + "\t" + f.gap);
            if (Boolean.getBoolean("primept.verifyCapture")) {
                try {
                    dev.laser.primept.CaptureParity.check(Minecraft.getInstance(), verify, app);
                } catch (Throwable e) {
                    Minecraft.getInstance().execute(Minecraft.getInstance()::stop);
                    throw new IOException("raw capture parity failed", e);
                }
            }
            Files.write(Minecraft.getInstance().gameDirectory.toPath().resolve("upload.tsv"),
                        lines);
            saved = true;
            Minecraft.getInstance().execute(Minecraft.getInstance()::stop);
        }
        frameStart = now;
        rawCopy = rawBytes = 0;
    }
    /** 记录游戏线程复制原始调色板与存储字的墙钟时间。 */
    public void recordCopy(long elapsed) {
        rawCopy += elapsed;
    }
    /** 统计进入实时区块 FFM 入口的完整数据包字节数。 */
    public void recordPacket(int bytes) {
        rawBytes += bytes;
    }
    /** FFM 捕获交接完成，随后由原生帧排空建网与发布工作。 */
    public void endCapture() {
        captureEnd = System.nanoTime();
    }
    /** 开始原生帧调用。 */
    public void beginDraw() {
        drawStart = System.nanoTime();
    }
    /** 每帧查询已发布实例，末帧等待本会话的 GPU fence。 */
    public void drawn(boolean drawn) throws Throwable {
        if (!drawn || saved)
            return;
        drawTime = System.nanoTime() - drawStart;
        if (warmFrames < 3) {
            if (++warmFrames == 3 && (int)visible.invokeExact(app, 1, timing) != 0)
                throw new IllegalStateException("unexpected warmup geometry");
            return;
        }
        count = (int)visible.invokeExact(app, 0, timing);
        stages = timing.toArray(JAVA_LONG);
        if (count < 0 || count > 64)
            throw new IllegalStateException("invalid visibility");
        if (count == 64 && finish == 0) {
            long wait = System.nanoTime();
            if ((int)visible.invokeExact(app, 1, timing) != 64)
                throw new IllegalStateException("GPU completion failed");
            finish = System.nanoTime();
            drain = finish - wait;
        }
    }
}
