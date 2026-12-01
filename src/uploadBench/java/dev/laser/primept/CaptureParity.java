package dev.laser.primept;

import static java.lang.foreign.ValueLayout.*;

import java.lang.foreign.*;
import java.lang.invoke.MethodHandle;
import java.util.*;
import net.minecraft.client.Minecraft;
import net.minecraft.core.*;
import net.minecraft.core.registries.Registries;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.biome.*;
import net.minecraft.world.level.block.*;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.*;

/** 基准专用的原版对照。每个样本同时核对完整方块邻域、各高度颜色和六向遮挡。 */
public final class CaptureParity {
    /** 计时结束后在隔离的 LevelChunk 上生成独立真值，交给原生解码器逐字核对。 */
    public static void check(Minecraft mc, MethodHandle verify, MemorySegment app)
        throws Throwable {
        var level = mc.level;
        var random = new SplittableRandom(227);
        int min = level.getMinSectionY(), max = level.getMaxSectionY();
        int ox = -7, oz = -11;
        var columns = new LevelChunk[36];
        Arrays.setAll(columns,
                      i -> new LevelChunk(level, new ChunkPos(ox + i % 6 - 1, oz + i / 6 - 1)));
        var registry = level.registryAccess().lookupOrThrow(Registries.BIOME);
        var biomeIds = registry.asHolderIdMap();
        var swamp = registry.getOrThrow(Biomes.SWAMP);
        var manager = level.getBiomeManager().withDifferentSource(
            (x, y,
             z) -> columns[(x >> 2) - ox + 1 + 6 * ((z >> 2) - oz + 1)].getNoiseBiome(x, y, z));
        var raw = new RawSections(mc, manager.biomeZoomSeed);
        var packet = new TerrainPacket(true);
        var expected = new TerrainPacket(true);
        var special =
            List.of(Blocks.AIR, Blocks.CAVE_AIR, Blocks.VOID_AIR, Blocks.STONE, Blocks.GRASS_BLOCK,
                    Blocks.WATER, Blocks.LAVA, Blocks.OAK_LEAVES, Blocks.BIRCH_LEAVES, Blocks.GLASS,
                    Blocks.POWDER_SNOW, Blocks.MANGROVE_ROOTS, Blocks.IRON_BARS, Blocks.GLASS_PANE,
                    Blocks.STONE_STAIRS, Blocks.OAK_SLAB);
        var states = new ArrayList<BlockState>();
        for (var b : special)
            states.addAll(b.getStateDefinition().getPossibleStates());
        var faces = Direction.values();
        int cases = 0;
        boolean leaves = mc.options.cutoutLeaves().get();
        try {
            for (int mode = 0; mode < 5; mode++) {
                int sectionY = new int[] {min, -1, 1, max, 0}[mode],
                    slot = new int[] {0, 21, 63, 32, 5}[mode];
                int sy = sectionY - (slot >> 4), sx = ox + (slot & 3), sz = oz + ((slot >> 2) & 3);
                int radius = new int[] {0, 3, 7, 3, 0}[mode];
                boolean cutout = (mode & 1) != 0;
                LeavesBlock.setCutoutLeaves(cutout);
                for (var column : columns)
                    for (int y = Math.max(min, sectionY - 1); y <= Math.min(max, sectionY + 1);
                         y++) {
                        var section = column.getSection(y - min);
                        for (int i = 0; i < 4096; i++) {
                            var state = switch (mode) {
                                case 0 -> Blocks.AIR.defaultBlockState();
                                case 1 ->
                                    random.nextBoolean() ? Blocks.STONE.defaultBlockState()
                                                         : Blocks.AIR.defaultBlockState();
                                case 2 -> states.get(random.nextInt(states.size()));
                                default ->
                                    Block.stateById(
                                        random.nextInt(Block.BLOCK_STATE_REGISTRY.size()));
                            };
                            section.setBlockState(i & 15, i >> 8, (i >> 4) & 15, state, false);
                        }
                        var biomes = (PalettedContainer<Holder<Biome>>)section.getBiomes();
                        for (int i = 0; i < 64; i++)
                            biomes.set(i & 3, i >> 4, (i >> 2) & 3,
                                       mode < 2
                                           ? swamp
                                           : biomeIds.byIdOrThrow(random.nextInt(biomeIds.size())));
                    }
                packet.clear();
                expected.clear();
                raw.write(packet, columns, ox, sy, oz, min, max, 2 * radius + (cutout ? 1 : 0),
                          1L << slot, 0);
                expected.integer(slot);
                for (int y = -1; y < 17; y++)
                    for (int z = -1; z < 17; z++)
                        for (int x = -1; x < 17; x++) {
                            int py = sectionY + (y >> 4);
                            var b =
                                py < min || py > max
                                    ? Blocks.VOID_AIR.defaultBlockState()
                                    : columns[7 + (sx - ox) + (x >> 4) + 6 * (sz - oz + (z >> 4))]
                                          .getSection(py - min)
                                          .getBlockState(x & 15, y & 15, z & 15);
                            expected.integer(Block.getId(b));
                        }
                for (int y = -1; y < 16; y++)
                    for (int z = sz * 16 - radius; z < sz * 16 + 16 + radius; z++)
                        for (int x = sx * 16 - radius; x < sx * 16 + 16 + radius; x++) {
                            var biome = manager.getBiome(x, sectionY * 16 + y, z).value();
                            expected.integer(biome.getGrassColor(x, z));
                            expected.integer(biome.getFoliageColor());
                            expected.integer(biome.getDryFoliageColor());
                            expected.integer(biome.getWaterColor());
                        }
                for (int i = 0; i < 20000; i++) {
                    var a = i % 3 == 0
                                ? Block.stateById(random.nextInt(Block.BLOCK_STATE_REGISTRY.size()))
                                : states.get(random.nextInt(states.size()));
                    var b = i % 5 == 0 ? a
                            : i % 3 == 0
                                ? Block.stateById(random.nextInt(Block.BLOCK_STATE_REGISTRY.size()))
                                : states.get(random.nextInt(states.size()));
                    int mask = 0;
                    for (var face : faces)
                        if (Block.shouldRenderFace(a, b, face))
                            mask |= 1 << face.ordinal();
                    expected.integer(Block.getId(a));
                    expected.integer(Block.getId(b));
                    expected.integer(mask);
                }
                if ((int)verify.invokeExact(app, MemorySegment.ofBuffer(packet.bytes()),
                                            packet.size(), MemorySegment.ofBuffer(expected.bytes()),
                                            expected.size()) != 0)
                    throw new IllegalStateException("native capture differs in case " + mode);
                cases++;
            }
        } finally {
            LeavesBlock.setCutoutLeaves(leaves);
        }
        System.out.println("Verified raw capture cases=" + cases);
    }
}
