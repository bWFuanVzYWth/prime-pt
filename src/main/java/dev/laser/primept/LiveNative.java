package dev.laser.primept;

import static java.lang.foreign.ValueLayout.*;

import java.lang.foreign.*;
import java.lang.invoke.MethodHandle;
import java.nio.ByteBuffer;
import java.nio.file.*;
import net.fabricmc.loader.api.FabricLoader;

final class LiveNative implements AutoCloseable {
    private static final String[] RR_LIBRARIES = {"sl.interposer.dll", "sl.common.dll",
                                                  "sl.dlss_d.dll", "nvngx_dlssd.dll"};
    private final Arena arena = Arena.ofShared();
    private final Path dll;
    private final MemorySegment app;
    final ByteBuffer camera;
    final ByteBuffer origin;

    private final MethodHandle models, scene, frame, reset, terrainEvent, plan, opacity, presets;
    final boolean physical;
    final boolean omm;
    final boolean ser;

    LiveNative(com.mojang.renderpearl.backend.vulkan.VulkanDevice device, boolean vanillaRt,
               boolean omm, boolean ser, boolean rr) throws Throwable {
        this.omm = omm;
        this.physical = !vanillaRt;
        this.ser = ser;
        var mod = FabricLoader.getInstance().getModContainer("prime_pt").orElseThrow();
        var directory = Files.createTempDirectory("prime-pt-live-");
        directory.toFile().deleteOnExit();
        dll = directory.resolve("prime_host_probe.dll");
        try {
            if (rr) {
                for (String name : RR_LIBRARIES)
                    Files.copy(mod.findPath("native/windows-x86_64/" + name).orElseThrow(),
                               directory.resolve(name));
            }
            Files.copy(mod.findPath("native/windows-x86_64/prime_host_probe.dll").orElseThrow(),
                       dll, StandardCopyOption.REPLACE_EXISTING);
            var library = SymbolLookup.libraryLookup(dll, arena);
            var linker = Linker.nativeLinker();
            var bind = linker.downcallHandle(
                library.findOrThrow("prime_device"),
                FunctionDescriptor.of(ADDRESS, JAVA_LONG, JAVA_LONG, JAVA_LONG, JAVA_LONG, JAVA_INT,
                                      JAVA_INT, JAVA_INT, JAVA_INT, ADDRESS));
            presets =
                linker.downcallHandle(library.findOrThrow("prime_presets"),
                                      FunctionDescriptor.of(JAVA_INT, ADDRESS, ADDRESS, JAVA_INT));
            opacity = linker.downcallHandle(
                library.findOrThrow("prime_opacity"),
                FunctionDescriptor.of(JAVA_INT, ADDRESS, JAVA_INT, JAVA_INT, ADDRESS, JAVA_INT));
            terrainEvent = linker.downcallHandle(
                library.findOrThrow("prime_terrain_event"),
                FunctionDescriptor.ofVoid(ADDRESS, JAVA_INT, JAVA_INT, JAVA_INT, JAVA_INT));
            plan = linker.downcallHandle(
                library.findOrThrow("prime_plan"),
                FunctionDescriptor.of(JAVA_INT, ADDRESS, JAVA_INT, JAVA_INT, JAVA_INT, JAVA_INT,
                                      JAVA_INT, JAVA_INT, JAVA_INT, JAVA_INT, ADDRESS, ADDRESS));
            scene =
                linker.downcallHandle(library.findOrThrow("prime_sections"),
                                      FunctionDescriptor.of(JAVA_INT, ADDRESS, ADDRESS, JAVA_INT));
            models =
                linker.downcallHandle(library.findOrThrow("prime_models"),
                                      FunctionDescriptor.of(JAVA_INT, ADDRESS, ADDRESS, JAVA_INT));
            frame = linker.downcallHandle(
                library.findOrThrow("prime_frame"),
                FunctionDescriptor.of(JAVA_INT, ADDRESS, ADDRESS, JAVA_LONG, JAVA_LONG, JAVA_LONG,
                                      JAVA_LONG, JAVA_LONG, JAVA_LONG, ADDRESS, JAVA_INT, JAVA_INT,
                                      JAVA_INT, JAVA_INT, JAVA_INT, JAVA_INT, JAVA_INT, JAVA_INT,
                                      JAVA_INT));
            reset = linker.downcallHandle(library.findOrThrow("prime_reset"),
                                          FunctionDescriptor.ofVoid(ADDRESS));
            camera = buffer(24 + 2 * 64 + 12 * 4);
            origin = buffer(24);
            var mc = net.minecraft.client.Minecraft.getInstance();
            var server = mc.getSingleplayerServer();
            String world =
                server == null
                    ? "multiplayer"
                    : server.getWorldPath(net.minecraft.world.level.storage.LevelResource.ROOT)
                          .toAbsolutePath()
                          .normalize()
                          .getFileName()
                          .toString();
            Path cache =
                Path.of(System.getProperty("primept.cacheRoot", FabricLoader.getInstance()
                                                                    .getGameDir()
                                                                    .resolve("prime-pt-cache")
                                                                    .toString()))
                    .resolve(world);
            if (!mc.level.dimension().equals(net.minecraft.world.level.Level.OVERWORLD))
                cache =
                    cache.resolve(mc.level.dimension().identifier().toString().replace(':', '_'));
            app = (MemorySegment)bind.invokeExact(
                device.instance().vkInstance().address(),
                device.vkDevice().getPhysicalDevice().address(), device.vkDevice().address(),
                device.graphicsQueue().vkQueue().address(),
                device.graphicsQueue().queueFamilyIndex(),
                vanillaRt ? 1
                : rr      ? 2
                          : 0,
                omm ? 1 : 0, ser ? 1 : 0, arena.allocateFrom(cache.toString()));
            if (app.address() == 0)
                throw new IllegalStateException("Cannot create ray tracing pipeline");

        } catch (Throwable e) {
            arena.close();
            cleanLibraries();
            throw e;
        }
    }

    private ByteBuffer buffer(int bytes) {
        return arena.allocate(bytes, 8).asByteBuffer().order(java.nio.ByteOrder.nativeOrder());
    }

    void terrainChanged(int x, int y, int z, ClientSession.TerrainEvent event) {
        try {
            terrainEvent.invokeExact(app, x, y, z, event.wireId);
        } catch (Throwable error) {
            throw new IllegalStateException(error);
        }
    }

    long plan(net.minecraft.core.BlockPos pos, int settings, boolean reload, int minY, int maxY,
              boolean allowBuild) throws Throwable {
        var out = MemorySegment.ofBuffer(origin);
        var mask = out.asSlice(16);
        int status =
            (int)plan.invokeExact(app, pos.getX(), pos.getY(), pos.getZ(), settings, reload ? 1 : 0,
                                  minY, maxY, allowBuild ? 1 : 0, out, mask);
        if (status != 0)
            throw new IllegalStateException("Terrain planning failed");
        return origin.getLong(16);
    }

    void sections(ByteBuffer packet) throws Throwable {
        int status =
            (int)scene.invokeExact(app, MemorySegment.ofBuffer(packet), packet.remaining());
        if (status != 0)
            throw new IllegalStateException("Section publish failed");
    }
    void opacity(int width, int height, ByteBuffer packet) throws Throwable {
        int status = (int)opacity.invokeExact(app, width, height, MemorySegment.ofBuffer(packet),
                                              packet.remaining());
        if (status != 0)
            throw new IllegalStateException("Cannot stage opacity sprites");
    }
    void presets(ByteBuffer packet) throws Throwable {
        transfer(presets, packet);
    }
    void models(ByteBuffer packet) throws Throwable {
        transfer(models, packet);
    }
    private void transfer(MethodHandle receiver, ByteBuffer packet) throws Throwable {
        int status =
            (int)receiver.invokeExact(app, MemorySegment.ofBuffer(packet), packet.remaining());
        if (status != 0)
            throw new IllegalStateException("Resource publish failed");
    }

    boolean frame(ByteBuffer camera, long target, long depth, long atlas, long particles,
                  long items, long ticks, ByteBuffer features, int width, int height,
                  net.minecraft.core.BlockPos player, int settings, int minY, int maxY)
        throws Throwable {
        int status = (int)frame.invokeExact(
            app, MemorySegment.ofBuffer(camera), target, depth, atlas, particles, items, ticks,
            MemorySegment.ofBuffer(features), features.remaining(), width, height, player.getX(),
            player.getY(), player.getZ(), settings, minY, maxY);
        if (status < 0)
            throw new IllegalStateException("First-hit dispatch failed");
        return status == 1;
    }

    private void cleanLibraries() {
        var directory = dll.getParent();
        for (String name : RR_LIBRARIES)
            deleteLibrary(directory.resolve(name));
        deleteLibrary(dll);
        deleteLibrary(directory);
    }
    private static void deleteLibrary(Path path) {
        try {
            Files.deleteIfExists(path);
        } catch (java.io.IOException e) {
            path.toFile().deleteOnExit();
        }
    }

    /** 先释放原生渲染资源，再卸载模块。 */
    @Override
    public void close() {
        try {
            reset.invokeExact(app);
        } catch (Throwable e) {
            throw new IllegalStateException(e);
        } finally {
            arena.close();
            cleanLibraries();
        }
    }
}
