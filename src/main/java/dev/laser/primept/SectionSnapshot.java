package dev.laser.primept;

import java.util.*;
import java.util.concurrent.ConcurrentHashMap;
import net.minecraft.client.Minecraft;
import net.minecraft.client.color.block.BlockColors;
import net.minecraft.client.model.geom.builders.UVPair;
import net.minecraft.client.renderer.block.*;
import net.minecraft.client.renderer.block.dispatch.*;
import net.minecraft.client.renderer.block.dispatch.multipart.MultiPartModel;
import net.minecraft.client.renderer.chunk.ChunkSectionLayer;
import net.minecraft.client.resources.model.geometry.BakedQuad;
import net.minecraft.core.*;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.biome.BiomeManager;
import net.minecraft.world.level.block.*;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.state.properties.*;
import net.minecraft.world.level.chunk.LevelChunk;

// 模型部件按资源世代编号。section 提供原始状态与生物群系采样，位置相关的模型和颜色选择由 Rust
// 完成。
final class SectionSnapshot {
    final BlockStateModelSet models;
    private final FluidStateModelSet fluids;
    final TerrainPacket newStates = new TerrainPacket();

    // 状态 ID 在本资源代内固定。邻域快照只在渲染线程的同步捕获期间使用。
    // 每个并行任务独占一个槽的暂存；目录换代会连同最近访问的状态对一起释放。
    static final class Slot {
        final int[] grid = new int[18 * 18 * 18];
        final long[] recentPairs = new long[4096];
        final TerrainPacket packet = new TerrainPacket();
        Slot() {
            Arrays.fill(recentPairs, -1L);
        }
    }
    private final boolean[] biomeTint = new boolean[Block.BLOCK_STATE_REGISTRY.size()];
    private final boolean[] modeled = new boolean[biomeTint.length];
    final Slot[] slots = new Slot[64];
    private final BlockColors colors = BlockColors.createDefault();

    private final IdentityHashMap<BlockStateModelPart, Integer> partIds = new IdentityHashMap<>();
    private final Set<Long> facePairs = ConcurrentHashMap.newKeySet();
    final TerrainPacket newFaces = new TerrainPacket();
    private static final Direction[] FACES = Direction.values();
    final TerrainPacket newParts = new TerrainPacket();

    SectionSnapshot(Minecraft mc) {
        Arrays.setAll(slots, i -> new Slot());
        models = mc.getModelManager().getBlockStateModelSet();
        fluids = mc.getModelManager().getFluidStateModelSet();
    }

    /** 在资源重载时读出原版状态、模型和流体表；世界邻接对仍随捕获增量提交。 */
    void prepareCatalog() {
        for (var state : Block.BLOCK_STATE_REGISTRY)
            writeStateInputs(state, Block.getId(state));
    }

    private int partId(BlockStateModelPart part) {
        Integer known = partIds.get(part);
        if (known != null)
            return known;
        int id = partIds.size();
        partIds.put(part, id);
        int start = newParts.size();
        newParts.integer(0);
        int count = 0;
        for (int face = 0; face <= FACES.length; face++) {
            for (BakedQuad q : part.getQuads(face == FACES.length ? null : FACES[face])) {
                newParts.integer(face);
                newParts.integer(q.materialInfo().tintIndex());
                var layer = q.materialInfo().layer();
                int material = layer == ChunkSectionLayer.CUTOUT ? 1 : layer.translucent() ? 16 : 0;
                var override = q.materialInfo().shadeDirectionOverride();
                var normal = override != null ? override : q.direction();
                // 高三位使用 Direction.ordinal() + 1，零留给无方向着色的实体与粒子。
                newParts.integer(material | ((normal.ordinal() + 1) << 5));
                newParts.integer(q.materialInfo().lightEmission());
                newParts.scalar(q.materialInfo().sprite().getU0());
                newParts.scalar(q.materialInfo().sprite().getV0());
                for (int i = 0; i < 4; i++) {
                    var p = q.position(i);
                    newParts.scalar(p.x());
                    newParts.scalar(p.y());
                    newParts.scalar(p.z());
                    long uv = q.packedUV(i);
                    newParts.scalar(UVPair.unpackU(uv));
                    newParts.scalar(UVPair.unpackV(uv));
                }
                count++;
            }
        }
        newParts.patch(start, count);
        return id;
    }

    // 一对状态只向原版查询一次六面的遮挡关系，Rust 用邻域中的实际状态查表。
    private void registerFaces(int a, int b, long[] recentPairs) {
        long key = ((long)a << 32) | Integer.toUnsignedLong(b);
        int slot = (a * 31 + b) & (recentPairs.length - 1);
        if (recentPairs[slot] == key)
            return;
        recentPairs[slot] = key;
        if (!facePairs.add(key))
            return;
        var state = Block.stateById(a);
        var neighbor = Block.stateById(b);
        int mask = 0;
        for (var face : FACES)
            if (Block.shouldRenderFace(state, neighbor, face))
                mask |= 1 << face.ordinal();
        synchronized (newFaces) {
            newFaces.integer(a);
            newFaces.integer(b);
            newFaces.integer(mask);
        }
    }

    private void writeStateInputs(BlockState state, int id) {
        var fluid = state.getFluidState();
        biomeTint[id] = !fluid.isEmpty() || !colors.getTintSources(state).isEmpty();
        modeled[id] = state.getRenderShape() == RenderShape.MODEL;
        int kind = fluid.isEmpty()                                ? 0
                   : fluid.is(net.minecraft.tags.FluidTags.WATER) ? 1
                   : fluid.is(net.minecraft.tags.FluidTags.LAVA)  ? 2
                                                                  : 0;
        newStates.integer(id);
        newStates.integer(kind);
        newStates.integer(fluid.getAmount());
        newStates.integer(state.getLightEmission());
        var block = state.getBlock();
        newStates.string(BuiltInRegistries.BLOCK.getKey(block).toString());
        newStates.integer(state.isSolid() ? 1 : 0);
        newStates.integer(state.is(net.minecraft.tags.BlockTags.BLOCKS_FLUID_FLOW) ? 1 : 0);
        newStates.integer(block instanceof HalfTransparentBlock ? 1 : 0);
        newStates.integer(block instanceof LeavesBlock ? 1 : 0);
        newStates.integer(state.hasOffsetFunction() ? 1 : 0);
        newStates.integer(block instanceof SpeleothemBlock ? 1 : 0);
        newStates.integer(block instanceof DoorBlock || block instanceof DoublePlantBlock ? 1 : 0);
        newStates.integer(state.getOptionalValue(BlockStateProperties.DOUBLE_BLOCK_HALF)
                                      .orElse(DoubleBlockHalf.LOWER) == DoubleBlockHalf.UPPER
                              ? 1
                              : 0);
        newStates.integer(
            state.getOptionalValue(BlockStateProperties.BED_PART).orElse(BedPart.HEAD) ==
                    BedPart.FOOT
                ? 1
                : 0);
        newStates.integer(state.getOptionalValue(BlockStateProperties.HORIZONTAL_FACING)
                              .orElse(Direction.NORTH)
                              .ordinal());
        newStates.integer(state.getOptionalValue(BlockStateProperties.POWER).orElse(0));
        newStates.integer(state.getOptionalValue(BlockStateProperties.AGE_7).orElse(0));
        for (var dir : FACES) {
            var boxes = state.getFaceOcclusionShape(dir).toAabbs();
            newStates.integer(boxes.size());
            for (var box : boxes) {
                for (var value :
                     new double[] {box.minX, box.minY, box.minZ, box.maxX, box.maxY, box.maxZ})
                    newStates.scalar((float)value);
            }
        }
        if (kind != 0) {
            var model = fluids.get(fluid);
            writeSprite(model.stillMaterial());
            writeSprite(model.flowingMaterial());
            writeSprite(model.overlayMaterial());
        }
        if (state.getRenderShape() == RenderShape.MODEL)
            writeModel(models.get(state), state);
        else
            newStates.integer(0);
    }

    // 烘焙后的 multipart 条件已经绑定到状态，传递匹配分支，位置相关选择留到 Rust。
    private void writeModel(BlockStateModel model, BlockState state) {
        if (model instanceof SingleVariant single) {
            newStates.integer(1);
            newStates.integer(partId(single.model));
        } else if (model instanceof WeightedVariants weighted) {
            newStates.integer(2);
            var entries = weighted.list.unwrap();
            newStates.integer(entries.size());
            for (var entry : entries) {
                newStates.integer(entry.weight());
                writeModel(entry.value(), state);
            }
        } else if (model instanceof MultiPartModel multi) {
            newStates.integer(3);
            var children = multi.shared.selectModels(state);
            newStates.integer(children.size());
            for (var child : children)
                writeModel(child, state);
        } else {
            throw new IllegalArgumentException("Unsupported block model: " +
                                               model.getClass().getName());
        }
    }

    private void writeSprite(net.minecraft.client.resources.model.sprite.Material.Baked m) {
        if (m == null) {
            for (int i = 0; i < 4; i++)
                newStates.scalar(0);
            return;
        }
        var s = m.sprite();
        newStates.scalar(s.getU0());
        newStates.scalar(s.getV0());
        newStates.scalar(s.getU1());
        newStates.scalar(s.getV1());
    }

    /** columns 是调用线程取得的 FULL 邻域，只在本轮所有捕获任务返回前借用。 */
    void capture(LevelChunk[] columns, int slot, int minSection, int maxSection, SectionPos section,
                 BiomeManager biomes, int radius, boolean leaves) {
        Slot scratch = slots[slot];
        int[] grid = scratch.grid;
        TerrainPacket out = scratch.packet;
        out.clear();
        out.integer(slot);
        out.integer(1);
        out.integer(leaves ? 1 : 0);
        out.integer(section.minBlockX());
        out.integer(section.minBlockY());
        out.integer(section.minBlockZ());
        int center = 7 + (slot & 3) + 6 * ((slot >> 2) & 3);
        int index = 0, previousId = 0;
        BlockState previous = null;
        for (int y = -1; y <= 16; y++) {
            int sy = section.y() + (y >> 4);
            for (int z = -1; z <= 16; z++) {
                int row = center + 6 * (z >> 4);
                for (int dx = -1; dx <= 1; dx++) {
                    var source = sy < minSection || sy > maxSection
                                     ? null
                                     : columns[row + dx].getSection(sy - minSection);
                    int first = dx < 0 ? -1 : dx == 0 ? 0 : 16;
                    int end = dx == 0 ? 16 : first + 1;
                    for (int x = first; x < end; x++) {
                        var state = source == null ? Blocks.VOID_AIR.defaultBlockState()
                                                   : source.getBlockState(x & 15, y & 15, z & 15);
                        if (state != previous) {
                            previous = state;
                            previousId = Block.getId(state);
                        }
                        grid[index++] = previousId;
                    }
                }
            }
        }
        out.words(grid);
        int biomeLayers = 0;
        for (int y = 0; y < 16; y++)
            for (int z = 0; z < 16; z++)
                for (int x = 0; x < 16; x++) {
                    int cell = ((y + 1) * 18 + z + 1) * 18 + x + 1;
                    int id = grid[cell];
                    if (biomeTint[id])
                        biomeLayers |= 3 << y;
                    if (!modeled[id])
                        continue;
                    for (var face : FACES)
                        registerFaces(id,
                                      grid[cell + face.getStepX() + 18 * face.getStepZ() +
                                           324 * face.getStepY()],
                                      scratch.recentPairs);
                }
        writeBiomes(columns, center, section, biomes, radius, biomeLayers, out);
    }

    // 26.3 BiomeManager.getBiome 的八个候选均在 (block−2)/4 的相邻两个 quart 内。
    // 全部相同时所有高度共用一个 XZ 颜色层，仍逐列计算依赖坐标的草色。
    private static void writeBiomes(LevelChunk[] columns, int center, SectionPos section,
                                    BiomeManager original, int radius, int layers,
                                    TerrainPacket out) {
        out.integer(radius);
        if (layers == 0) {
            out.integer(0);
            return;
        }
        int bx = section.minBlockX(), by = section.minBlockY(), bz = section.minBlockZ();
        int x0 = (bx - radius - 2) >> 2, z0 = (bz - radius - 2) >> 2, y0 = (by - 3) >> 2;
        int side = ((bx + 15 + radius - 2) >> 2) + 2 - x0;
        int height = ((by + 15 - 2) >> 2) + 2 - y0;
        @SuppressWarnings("unchecked")
        Holder<Biome>[] samples = (Holder<Biome>[]) new Holder<?>[side * side * height];
        boolean uniform = true;
        int n = 0;
        for (int y = y0; y < y0 + height; y++)
            for (int z = z0; z < z0 + side; z++)
                for (int x = x0; x < x0 + side; x++) {
                    int dx = (x >> 2) - section.x(), dz = (z >> 2) - section.z();
                    var biome = columns[center + dx + 6 * dz].getNoiseBiome(x, y, z);
                    samples[n++] = biome;
                    uniform &= biome == samples[0];
                }
        out.integer(uniform ? layers | Integer.MIN_VALUE : layers);
        var manager = uniform
                          ? null
                          : original.withDifferentSource(
                                (x, y, z) -> samples[((y - y0) * side + z - z0) * side + x - x0]);
        for (int y = -1; y < 16; y++) {
            if ((layers & (1 << (y + 1))) == 0)
                continue;
            for (int z = bz - radius; z < bz + 16 + radius; z++)
                for (int x = bx - radius; x < bx + 16 + radius; x++) {
                    var biome =
                        uniform ? samples[0].value() : manager.getBiome(x, by + y, z).value();
                    out.integer(biome.getGrassColor(x, z));
                    out.integer(biome.getFoliageColor());
                    out.integer(biome.getDryFoliageColor());
                    out.integer(biome.getWaterColor());
                }
            if (uniform)
                break;
        }
    }
}
