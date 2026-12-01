package dev.laser.primept;

import java.io.*;
import java.nio.ByteBuffer;
import java.nio.file.*;
import java.util.*;
import java.util.concurrent.Callable;
import java.util.concurrent.ForkJoinPool;
import net.minecraft.SharedConstants;
import net.minecraft.client.Minecraft;
import net.minecraft.client.renderer.texture.TextureAtlas;
import net.minecraft.core.SectionPos;
import net.minecraft.nbt.*;
import net.minecraft.util.datafix.*;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.biome.BiomeManager;
import net.minecraft.world.level.chunk.*;
import net.minecraft.world.level.chunk.storage.*;

// 隔离客户端提供当前资源模型及注册表；仅读取源世界的 Anvil 文件，从不启动该世界。
final class SectionExport {
    private final Minecraft mc;
    private final Path regions;
    private final SectionSnapshot snapshot;
    private final PalettedContainerFactory factory;
    private final BiomeManager biomes;
    private final CompoundTag context = new CompoundTag();
    private final int min, max, radius;
    private final boolean leaves;
    private final TerrainPacket packet = new TerrainPacket();
    private final LevelChunk blank;
    private final int current = SharedConstants.getCurrentVersion().dataVersion().version();

    private SectionExport(Minecraft mc, Path save) throws IOException {
        this.mc = mc;
        regions = save.resolve("dimensions/minecraft/overworld/region");
        var settings = NbtIo
                           .readCompressed(save.resolve("data/minecraft/world_gen_settings.dat"),
                                           NbtAccounter.unlimitedHeap())
                           .getCompoundOrEmpty("data");
        var dimension =
            settings.getCompoundOrEmpty("dimensions").getCompoundOrEmpty("minecraft:overworld");
        context.putString("dimension", "minecraft:overworld");
        context.putString(
            "generator", dimension.getCompoundOrEmpty("generator").getString("type").orElseThrow());
        biomes = new BiomeManager((x, y, z) -> {
            throw new IllegalStateException("uncaptured biome");
        }, BiomeManager.obfuscateSeed(settings.getLong("seed").orElseThrow()));
        snapshot = new SectionSnapshot(mc);
        factory = PalettedContainerFactory.create(mc.level.registryAccess());
        min = mc.level.getMinSectionY();
        max = mc.level.getMaxSectionY();
        radius = mc.options.biomeBlendRadius().get();
        leaves = mc.options.cutoutLeaves().get();
        blank = new LevelChunk(mc.level, new ChunkPos(0, 0));
    }

    static void run(Minecraft mc, Path save, Path dest, String writer) throws Exception {
        if (!mc.level.dimension().equals(net.minecraft.world.level.Level.OVERWORLD))
            throw new IOException("export host must be in overworld");
        Path source = save.toRealPath();
        if (mc.getSingleplayerServer() != null &&
            Files.isSameFile(source, mc.getSingleplayerServer().getWorldPath(
                                         net.minecraft.world.level.storage.LevelResource.ROOT)))
            throw new IOException("use a separate host world");
        if (dest.toFile().getCanonicalFile().toPath().startsWith(source))
            throw new IOException("cache output inside source save");
        Files.createDirectories(dest);
        new SectionExport(mc, source).export(dest, writer);
    }

    private void export(Path dest, String writer) throws Exception {
        Process process = new ProcessBuilder(writer, dest.toString())
                              .redirectError(ProcessBuilder.Redirect.INHERIT)
                              .start();
        Path index = Files.createTempFile(dest, "sections-", ".tmp");
        try {
            try (var out = new DataOutputStream(
                     new BufferedOutputStream(process.getOutputStream(), 1 << 20));
                 var manifest = Files.newBufferedWriter(index);
                 var pool =
                     new ForkJoinPool(Math.min(12, Runtime.getRuntime().availableProcessors()));
                 var files = Files.list(regions)) {
                snapshot.prepareCatalog();
                var atlas =
                    mc.getTextureManager().getTexture(TextureAtlas.LOCATION_BLOCKS).getTexture();
                packet.integer(atlas.getWidth(0));
                packet.integer(atlas.getHeight(0));
                append(snapshot.newStates);
                append(snapshot.newParts);
                append(snapshot.newFaces);
                writePacket(out);
                // 与静止在首帧的 MERS 预设共用同一图集布局。
                var pixels = atlasPixels(VanillaMaterials.atlas(mc, TextureAtlas.LOCATION_BLOCKS));
                out.writeInt(pixels.length);
                out.write(pixels);
                packet.append(VanillaMaterials.capture(mc, false).bytes());
                writePacket(out);
                snapshot.newStates.clear();
                snapshot.newParts.clear();
                long total = 0;
                for (Path path :
                     files
                         .filter(
                             f -> f.getFileName().toString().matches("r\\.-?\\d+\\.-?\\d+\\.mca"))
                         .sorted()
                         .toList()) {
                    String[] name = path.getFileName().toString().split("\\.");
                    int rx = Integer.parseInt(name[1]), rz = Integer.parseInt(name[2]);
                    long n = region(rx, rz, out, manifest, pool);
                    total += n;
                    System.out.println("Section export " + path.getFileName() + " groups=" + n +
                                       " total=" + total);
                }
                out.writeInt(0);
            }
            if (process.waitFor() != 0)
                throw new IOException("mesh writer failed");
            Files.move(index, dest.resolve("sections.tsv"), StandardCopyOption.REPLACE_EXISTING,
                       StandardCopyOption.ATOMIC_MOVE);
        } finally {
            process.destroy();
            Files.deleteIfExists(index);
        }
    }

    private static byte[] atlasPixels(TextureAtlas atlas) {
        int width = atlas.getTexture().getWidth(0), height = atlas.getTexture().getHeight(0);
        byte[] pixels = new byte[Math.multiplyExact(Math.multiplyExact(width, height), 4)];
        for (var sprite : atlas.sprites) {
            var contents = sprite.contents();
            var image = contents.byMipLevel[0];
            int w = contents.width(), h = contents.height();
            int frame = contents.isAnimated() ? contents.getUniqueFrames().getInt(0) : 0;
            int columns = image.getWidth() / w;
            int sx = (frame % columns) * w, sy = (frame / columns) * h;
            int left = Math.round(sprite.getU0() * width), top =
                                                               Math.round(sprite.getV0() * height);
            for (int y = 0; y < h; y++)
                for (int x = 0; x < w; x++) {
                    int color = image.getPixel(sx + x, sy + y);
                    int at = 4 * ((top + y) * width + left + x);
                    pixels[at] = (byte)(color >> 16);
                    pixels[at + 1] = (byte)(color >> 8);
                    pixels[at + 2] = (byte)color;
                    pixels[at + 3] = (byte)(color >>> 24);
                }
        }
        return pixels;
    }

    private void append(TerrainPacket part) {
        packet.integer(part.size());
        packet.append(part.bytes());
    }
    private void writePacket(DataOutputStream out) throws IOException {
        out.writeInt(packet.size());
        out.write(packet.bytes().array(), 0, packet.size());
        packet.clear();
    }

    private long region(int rx, int rz, DataOutputStream out, BufferedWriter manifest,
                        ForkJoinPool pool) throws Exception {
        byte[][] files = new byte[9][];
        for (int dz = -1; dz <= 1; dz++)
            for (int dx = -1; dx <= 1; dx++) {
                Path p = regions.resolve("r." + (rx + dx) + "." + (rz + dz) + ".mca");
                if (Files.exists(p))
                    files[4 + dx + 3 * dz] = Files.readAllBytes(p);
            }
        // 加载一圈真实邻居。没有分配的列仅向邻接采样提供空气与默认生物群系。
        LevelChunk[] columns = new LevelChunk[34 * 34];
        var reads = new ArrayList<Callable<Void>>();
        for (int row = 0; row < 34; row++) {
            int z = row - 1;
            reads.add(() -> {
                for (int x = -1; x <= 32; x++)
                    columns[(z + 1) * 34 + x + 1] =
                        column(files[4 + (x >> 5) + 3 * (z >> 5)], rx * 32 + x, rz * 32 + z);
                return null;
            });
        }
        for (var job : pool.invokeAll(reads))
            job.get();
        long groups = 0;
        for (int z = 0; z < 32; z += 4)
            for (int x = 0; x < 32; x += 4) {
                LevelChunk[] neighbors = new LevelChunk[36];
                for (int k = 0; k < 36; k++) {
                    var col = columns[(z + k / 6) * 34 + x + k % 6];
                    neighbors[k] = col == null ? blank : col;
                }
                for (int y = min >> 2; y <= max >> 2; y++) {
                    long present = 0, solid = 0;
                    for (int i = 0; i < 64; i++) {
                        int dy = y * 4 + (i >> 4), dx = i & 3, dz = (i >> 2) & 3;
                        var col = columns[(z + dz + 1) * 34 + x + dx + 1];
                        if (col == null)
                            continue;
                        present |= 1L << i;
                        if (dy >= min && dy <= max && !col.getSection(dy - min).hasOnlyAir())
                            solid |= 1L << i;
                    }
                    if (solid == 0)
                        continue;
                    batch(out, pool, neighbors, rx * 32 + x, y * 4, rz * 32 + z, present, solid);
                    manifest.write((rx * 8 + x / 4) + "\t" + y + "\t" + (rz * 8 + z / 4) + "\t" +
                                   Long.toUnsignedString(solid, 16) + "\n");
                    groups++;
                }
            }
        return groups;
    }

    private LevelChunk column(byte[] file, int x, int z) throws IOException {
        if (file == null)
            return null;
        var header = ByteBuffer.wrap(file);
        int location = header.getInt(4 * ((x & 31) + 32 * (z & 31)));
        if (location == 0)
            return null;
        int off = (location >>> 8) * 4096;
        int length = header.getInt(off) - 1, type = Byte.toUnsignedInt(file[off + 4]);
        InputStream compressed =
            (type & 128) != 0 ? Files.newInputStream(regions.resolve("c." + x + "." + z + ".mcc"))
                              : new ByteArrayInputStream(file, off + 5, length);
        CompoundTag chunk;
        try (compressed; var input = new DataInputStream(
                             RegionFileVersion.fromId(type & 127).wrap(compressed))) {
            chunk = NbtIo.read(input);
        }
        int version = chunk.getIntOr("DataVersion", -1);
        if (version > current)
            throw new IOException("unsupported future chunk version " + version);
        if (version < current) {
            SimpleRegionStorage.injectDatafixingContext(chunk, context);
            chunk = DataFixTypes.CHUNK.updateToCurrentVersion(DataFixers.getDataFixer(), chunk,
                                                              version);
        }
        if (chunk.getIntOr("xPos", Integer.MIN_VALUE) != x ||
            chunk.getIntOr("zPos", Integer.MIN_VALUE) != z)
            throw new IOException("chunk position mismatch at " + x + "," + z);
        var parsed = SerializableChunkData.parse(mc.level, factory, chunk);
        if (parsed == null)
            throw new IOException("cannot decode stored chunk " + x + "," + z);
        var col = new LevelChunk(mc.level, new ChunkPos(x, z));
        for (var section : parsed.sectionData()) {
            if (section.chunkSection() == null)
                continue;
            if (section.y() >= min && section.y() <= max)
                col.getSections()[section.y() - min] = section.chunkSection();
            else if (!section.chunkSection().hasOnlyAir())
                throw new IOException("stored terrain outside host dimension height at " + x + "," +
                                      section.y() + "," + z);
        }
        return col;
    }

    private void batch(DataOutputStream out, ForkJoinPool pool, LevelChunk[] cols, int x, int y,
                       int z, long present, long solid) throws Exception {
        snapshot.newFaces.clear();
        var jobs = new ArrayList<Callable<Void>>();
        for (long bits = solid; bits != 0; bits &= bits - 1) {
            int slot = Long.numberOfTrailingZeros(bits);
            var pos = SectionPos.of(x + (slot & 3), y + (slot >> 4), z + ((slot >> 2) & 3));
            jobs.add(() -> {
                snapshot.capture(cols, slot, min, max, pos, biomes, radius, leaves);
                return null;
            });
        }
        for (var job : pool.invokeAll(jobs))
            job.get();
        out.writeInt(1);
        out.writeInt(x >> 2);
        out.writeInt(y >> 2);
        out.writeInt(z >> 2);
        out.writeLong(present);
        packet.integer(0);
        packet.integer(0);
        packet.integer(0);
        append(snapshot.newFaces);
        for (long bits = present & ~solid; bits != 0; bits &= bits - 1) {
            packet.integer(Long.numberOfTrailingZeros(bits));
            packet.integer(0);
        }
        for (long bits = solid; bits != 0; bits &= bits - 1)
            packet.append(snapshot.slots[Long.numberOfTrailingZeros(bits)].packet.bytes());
        writePacket(out);
    }
}
