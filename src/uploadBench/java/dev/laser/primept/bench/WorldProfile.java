package dev.laser.primept.bench;

import static java.lang.foreign.ValueLayout.*;

import com.sun.management.OperatingSystemMXBean;
import java.io.*;
import java.lang.foreign.*;
import java.lang.invoke.MethodHandle;
import java.lang.management.ManagementFactory;
import java.lang.management.ThreadMXBean;
import java.nio.file.*;
import java.util.*;
import net.minecraft.client.Minecraft;
import net.minecraft.core.BlockPos;

/** 在真实世界绘制入口间采样。相邻两次捕获间的事件和进程 CPU 都属于前一帧。 */
public final class WorldProfile {
    /** 每个原生会话持有本次测量，随客户端一起结束。 */
    public interface Owner {
        /** 返回与当前原生设备同寿命的采样器。 */
        WorldProfile profile();
    }
    private static final int WORDS = 31;
    private static final String HEADER =
        "epoch_ms elapsed_ns gap_ns cpu_ns render_cpu_ns mesh_budget distance columns x y z "
        + "capture_ns plan_ns plans response_ns packets missing bytes draw_ns event_ns events "
        + "visible host_upload_ns mesh_peak_ns merge_peak_ns assemble_peak_ns material_peak_ns "
        + "batch_ns fence_ns decode_ns route_ns encode_ns concat_ns quads groups attr_bytes "
        + "first_ready_ns receive_wait_ns slots region_plan_ns coverage_ns retire_ns dynamic_ns "
        + "presented_ns draw_setup_ns sky_ns rr_ns submit_ns retire_geometry_ns retired_regions "
        + "frame_number received_frame issued_jobs";
    private final OperatingSystemMXBean os =
        ManagementFactory.getPlatformMXBean(OperatingSystemMXBean.class);
    private final ThreadMXBean threads = ManagementFactory.getThreadMXBean();
    private final MemorySegment buffer;
    private final MethodHandle frame;
    private final ArrayList<long[]> rows = new ArrayList<>();
    private long[] row;
    private long start, begin, cpu, renderCpu, drawStart;
    private final boolean fly = Boolean.getBoolean("primept.profileFly");
    private boolean moved, finished;

    /** 只读出当帧的原生计数，采样不会排空 GPU。 */
    public WorldProfile(Arena arena, Path dll, MemorySegment app) {
        buffer = arena.allocate(JAVA_LONG, WORDS);
        frame = Linker.nativeLinker()
                    .downcallHandle(
                        SymbolLookup.libraryLookup(dll, arena).findOrThrow("prime_bench_frame"),
                        FunctionDescriptor.of(JAVA_INT, ADDRESS, JAVA_INT, ADDRESS, JAVA_INT))
                    .bindTo(app);
    }
    /** 从进图的首个有效构建帧开始，25 秒后让服务端移动玩家，再观察 35 秒。 */
    public void begin(Minecraft mc, BlockPos pos, int meshBudget) throws IOException {
        if (finished || (start == 0 && mc.options.getEffectiveRenderDistance() != 32))
            return;
        long now = System.nanoTime(), process = os.getProcessCpuTime(),
             render = threads.getCurrentThreadCpuTime();
        if (start == 0)
            start = now;
        if (row != null) {
            row[2] = now - begin;
            row[3] = process - cpu;
            row[4] = render - renderCpu;
            rows.add(row);
        }
        long elapsed = now - start;
        if (elapsed >= 60_000_000_000L) {
            finished = true;
            if (fly)
                mc.options.keyUp.setDown(false);
            row = null;
            try (var file = Files.newBufferedWriter(
                     mc.gameDirectory.toPath().resolve("world-profile.tsv"))) {
                file.write(HEADER.replace(' ', '\t'));
                file.newLine();
                for (var sample : rows) {
                    for (int i = 0; i < sample.length; i++) {
                        if (i != 0)
                            file.write('\t');
                        file.write(Long.toString(sample[i]));
                    }
                    file.newLine();
                }
            }
            mc.execute(mc::stop);
            return;
        }
        row = new long[22 + WORDS];
        row[0] = System.currentTimeMillis();
        row[1] = elapsed;
        row[5] = meshBudget;
        row[6] = mc.options.getEffectiveRenderDistance();
        row[7] = mc.level.getChunkSource().getLoadedChunksCount();
        row[8] = pos.getX();
        row[9] = pos.getY();
        row[10] = pos.getZ();
        begin = now;
        cpu = process;
        renderCpu = render;
        if (!moved && elapsed >= 25_000_000_000L) {
            moved = true;
            var server = mc.getSingleplayerServer();
            int x = pos.getX() + 512, z = pos.getZ();
            server.execute(() -> {
                var source = server.createCommandSourceStack();
                server.getCommands().performPrefixedCommand(source, "gamemode spectator @p");
                if (!fly)
                    server.getCommands().performPrefixedCommand(source, "tp @p " + x + " 125 " + z);
            });
        }
        if (moved && fly && mc.player.isSpectator()) {
            mc.player.setYRot(-90f);
            mc.player.setXRot(0f);
            mc.options.keyUp.setDown(true);
        }
    }
    /** 游戏线程完成本帧预算内的规划与捕获。 */
    public void captured() {
        if (row != null)
            row[11] = System.nanoTime() - begin;
    }
    /** 记录一次原生规划调用。 */
    public void plan(long ns) {
        if (row != null) {
            row[12] += ns;
            row[13]++;
        }
    }
    /** 记录一次捕获响应和缺列报告。 */
    public void response(long ns, int bytes, boolean missing) {
        if (row != null) {
            row[14] += ns;
            row[15]++;
            if (missing)
                row[16]++;
            row[17] += bytes;
        }
    }
    /** 记录游戏世界发出的地形更新。 */
    public void event(long ns) {
        if (row != null) {
            row[19] += ns;
            row[20]++;
        }
    }
    /** 进入正常的原生绘制入口。 */
    public void beginDraw() {
        drawStart = System.nanoTime();
    }
    /** 在原生调用返回后取出本帧墙钟耗时与并行阶段计数。 */
    public void endDraw() throws Throwable {
        if (row == null)
            return;
        row[18] = System.nanoTime() - drawStart;
        int visible = (int)frame.invokeExact(0, buffer, WORDS);
        if (visible < 0)
            throw new IOException("native sampling failed");
        row[21] = visible;
        for (int i = 0; i < WORDS; i++)
            row[22 + i] = buffer.getAtIndex(JAVA_LONG, i);
    }
}
