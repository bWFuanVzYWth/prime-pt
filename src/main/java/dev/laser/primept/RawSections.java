package dev.laser.primept;

import java.util.*;
import net.minecraft.client.Minecraft;
import net.minecraft.core.*;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.tags.BlockTags;
import net.minecraft.world.level.biome.*;
import net.minecraft.world.level.block.*;
import net.minecraft.world.level.chunk.*;
import net.minecraft.world.level.levelgen.synth.GradientNoise;
import net.minecraft.world.phys.shapes.*;

/** 游戏线程独占转发缓冲。资源换代时发送静态规则输入，每次捕获只复制所需 section 的原始存储。 */
final class RawSections {
    private final IdMap<Holder<Biome>> biomeIds;
    private final long zoomSeed;
    private final boolean[] needed = new boolean[216];
    private static final Direction[] FACES = Direction.values();
    RawSections(Minecraft mc, long zoomSeed) {
        biomeIds = mc.level.registryAccess().lookupOrThrow(Registries.BIOME).asHolderIdMap();
        this.zoomSeed = zoomSeed;
    }
    // 记录 26.3 的状态属性和遮挡形状。相同的原版形状只传一次。
    void appendCatalog(TerrainPacket out) {
        int start = out.size();
        out.integer(0);
        out.integer(-1);
        out.longWord(zoomSeed);
        var noise = (GradientNoise)Biome.BIOME_INFO_NOISE;
        out.coordinate(noise.offsetX);
        out.coordinate(noise.offsetY);
        out.append(java.nio.ByteBuffer.wrap(noise.perms));
        out.integer(biomeIds.size());
        for (int i = 0; i < biomeIds.size(); i++) {
            var biome = biomeIds.byIdOrThrow(i).value();
            out.integer(switch (biome.getSpecialEffects().grassColorModifier()) {
                case NONE -> 0;
                case SWAMP -> 1;
                case DARK_FOREST -> 2;
            });
            out.integer(biome.getBaseGrassColor());
            out.integer(biome.getFoliageColor());
            out.integer(biome.getDryFoliageColor());
            out.integer(biome.getWaterColor());
        }
        var shapes = new IdentityHashMap<VoxelShape, Integer>();
        var ordered = new ArrayList<VoxelShape>();
        for (var shape : new VoxelShape[] {Shapes.empty(), Shapes.block()}) {
            shapes.put(shape, ordered.size());
            ordered.add(shape);
        }
        out.integer(Block.BLOCK_STATE_REGISTRY.size());
        for (var state : Block.BLOCK_STATE_REGISTRY) {
            var block = state.getBlock();
            out.integer(Block.getId(state));
            out.integer(BuiltInRegistries.BLOCK.getId(block));
            int kind = block instanceof HalfTransparentBlock || block instanceof PowderSnowBlock ? 1
                       : block instanceof IronBarsBlock                                          ? 2
                       : block instanceof LeavesBlock                                            ? 3
                       : block instanceof MangroveRootsBlock                                     ? 4
                       : block instanceof LiquidBlock ? 5
                                                      : 0;
            int present = 0, connected = 0;
            if (block instanceof IronBarsBlock || state.is(BlockTags.BARS))
                for (var face : FACES) {
                    var prop = CrossCollisionBlock.PROPERTY_BY_DIRECTION.get(face);
                    if (prop != null && state.hasProperty(prop)) {
                        present |= 1 << face.ordinal();
                        if (state.getValue(prop))
                            connected |= 1 << face.ordinal();
                    }
                }
            out.integer(kind | (state.is(BlockTags.BARS) ? 8 : 0) |
                        (block == Blocks.MANGROVE_ROOTS ? 16 : 0) | present << 5 | connected << 11);
            for (var face : FACES) {
                var shape = state.getFaceOcclusionShape(face);
                var id = shapes.get(shape);
                if (id == null) {
                    id = ordered.size();
                    shapes.put(shape, id);
                    ordered.add(shape);
                }
                out.integer(id);
            }
        }
        out.integer(ordered.size());
        for (var shape : ordered) {
            var boxes = shape.toAabbs();
            out.integer(boxes.size());
            for (var box : boxes) {
                out.coordinate(box.minX);
                out.coordinate(box.minY);
                out.coordinate(box.minZ);
                out.coordinate(box.maxX);
                out.coordinate(box.maxY);
                out.coordinate(box.maxZ);
            }
        }
        out.patch(start, out.size() - start - 4);
    }
    private static <T> void palette(TerrainPacket out, PalettedContainer<T> source,
                                    IdMap<T> registry) {
        var data = source.data;
        var palette = data.palette();
        int size = palette instanceof GlobalPalette<?> ? 0 : palette.getSize();
        out.integer(data.storage().getBits());
        out.integer(size);
        for (int i = 0; i < size; i++)
            out.integer(registry.getIdOrThrow(palette.valueFor(i)));
        if (data.storage().getBits() != 0)
            out.longs(data.storage().getRaw());
    }
    // 一个包共享 6³ 邻域；部分脏槽只交接其实际依赖的 section。
    void write(TerrainPacket out, LevelChunk[] columns, int sx, int sy, int sz, int min, int max,
               int settings, long selected, long empty) {
        Arrays.fill(needed, false);
        out.integer(-1);
        out.longWord(selected);
        out.longWord(empty);
        out.integer(sx);
        out.integer(sy);
        out.integer(sz);
        out.integer(min);
        out.integer(max);
        out.integer(settings & 255);
        for (long mask = selected; mask != 0; mask &= mask - 1) {
            int slot = Long.numberOfTrailingZeros(mask);
            int base = (slot & 3) + 6 * ((slot >> 2) & 3) + 36 * (slot >> 4);
            for (int y = 0; y < 3; y++)
                for (int z = 0; z < 3; z++)
                    Arrays.fill(needed, base + y * 36 + z * 6, base + y * 36 + z * 6 + 3, true);
        }
        for (int i = 0; i < 216; i++)
            if (needed[i]) {
                out.integer(i);
                int y = sy + i / 36 - 1;
                var section = columns[i % 36].getSection(Math.clamp(y, min, max) - min);
                if (y < min || y > max) {
                    out.integer(0);
                    out.integer(1);
                    out.integer(Block.getId(Blocks.VOID_AIR.defaultBlockState()));
                } else
                    palette(out, section.getStates(), Block.BLOCK_STATE_REGISTRY);
                var biomes = section.getBiomes();
                if (biomes instanceof PalettedContainer<Holder<Biome>> packed)
                    palette(out, packed, biomeIds);
                else {
                    // 其余只读实现仍可以按原版的 64 个 quart 样本交接。
                    out.integer(32);
                    out.integer(0);
                    for (int j = 0; j < 64; j++)
                        out.integer(biomeIds.getIdOrThrow(biomes.get(j & 3, j >> 4, (j >> 2) & 3)));
                }
            }
    }
}
