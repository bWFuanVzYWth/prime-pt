package dev.laser.primept;

import it.unimi.dsi.fastutil.longs.LongOpenHashSet;
import java.util.*;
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
import net.minecraft.world.level.block.*;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.state.properties.*;
import net.minecraft.world.level.chunk.LevelChunkSection;

// 模型部件按资源世代编号。section 提供原始状态与生物群系采样，位置相关的模型和颜色选择由 Rust
// 完成。
final class SectionSnapshot {
    final BlockStateModelSet models;
    private final FluidStateModelSet fluids;
    private final it.unimi.dsi.fastutil.ints.IntOpenHashSet sentStates =
        new it.unimi.dsi.fastutil.ints.IntOpenHashSet();
    final TerrainPacket newStates = new TerrainPacket();

    private final BlockColors colors = BlockColors.createDefault();

    private final IdentityHashMap<BlockStateModelPart, Integer> partIds = new IdentityHashMap<>();
    private final LongOpenHashSet facePairs = new LongOpenHashSet();
    final TerrainPacket newFaces = new TerrainPacket();
    private static final Direction[] FACES = Direction.values();
    final TerrainPacket newParts = new TerrainPacket();

    SectionSnapshot(Minecraft mc) {
        models = mc.getModelManager().getBlockStateModelSet();
        fluids = mc.getModelManager().getFluidStateModelSet();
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
                newParts.integer(q.materialInfo().layer() == ChunkSectionLayer.CUTOUT ? 1 : 0);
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
    private void registerFaces(BlockState state, BlockState neighbor) {
        int a = Block.getId(state), b = Block.getId(neighbor);
        long key = ((long)a << 32) | Integer.toUnsignedLong(b);
        if (!facePairs.add(key))
            return;
        int mask = 0;
        for (var face : FACES)
            if (Block.shouldRenderFace(state, neighbor, face))
                mask |= 1 << face.ordinal();
        newFaces.integer(a);
        newFaces.integer(b);
        newFaces.integer(mask);
    }

    private void writeStateInputs(BlockState state, int id) {
        if (!sentStates.add(id))
            return;
        var fluid = state.getFluidState();
        int kind = fluid.isEmpty()                                ? 0
                   : fluid.is(net.minecraft.tags.FluidTags.WATER) ? 1
                   : fluid.is(net.minecraft.tags.FluidTags.LAVA)  ? 2
                                                                  : 0;
        newStates.integer(id);
        newStates.integer(kind);
        newStates.integer(fluid.getAmount());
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

    void capture(Minecraft mc, LevelChunkSection source, SectionPos section, TerrainPacket out) {
        var level = mc.level;
        out.integer(mc.options.cutoutLeaves().get() ? 1 : 0);
        out.integer(section.minBlockX());
        out.integer(section.minBlockY());
        out.integer(section.minBlockZ());
        var pos = new BlockPos.MutableBlockPos();
        var states = new BlockState[18 * 18 * 18];
        // 16³ 状态外加一格邻域，包含跨 section 的遮挡输入。
        for (int y = -1; y <= 16; y++)
            for (int z = -1; z <= 16; z++)
                for (int x = -1; x <= 16; x++) {
                    boolean interior = x >= 0 && x < 16 && y >= 0 && y < 16 && z >= 0 && z < 16;
                    var state = interior ? source.getBlockState(x, y, z)
                                         : level.getBlockState(pos.set(section.minBlockX() + x,
                                                                       section.minBlockY() + y,
                                                                       section.minBlockZ() + z));
                    states[((y + 1) * 18 + z + 1) * 18 + x + 1] = state;
                    int id = Block.getId(state);
                    writeStateInputs(state, id);
                    out.integer(id);
                }
        int biomeLayers = 0;
        for (int y = 0; y < 16; y++)
            for (int z = 0; z < 16; z++)
                for (int x = 0; x < 16; x++) {
                    int cell = ((y + 1) * 18 + z + 1) * 18 + x + 1;
                    var state = states[cell];
                    if (!state.getFluidState().isEmpty() || !colors.getTintSources(state).isEmpty())
                        biomeLayers |= 3 << y;
                    if (state.getRenderShape() != RenderShape.MODEL)
                        continue;
                    for (var face : FACES)
                        registerFaces(state, states[cell + face.getStepX() + 18 * face.getStepZ() +
                                                    324 * face.getStepY()]);
                }
        writeBiomes(mc, section, biomeLayers, out);
    }

    // 采集每个需要着色的水平层及下层，包含生物群系混合的水平邻域。
    private void writeBiomes(Minecraft mc, SectionPos section, int layers, TerrainPacket out) {
        int radius = mc.options.biomeBlendRadius().get();
        out.integer(radius);
        out.integer(layers);
        var pos = new BlockPos.MutableBlockPos();
        for (int y = -1; y < 16; y++) {
            if ((layers & (1 << (y + 1))) == 0)
                continue;
            for (int z = -radius; z < 16 + radius; z++)
                for (int x = -radius; x < 16 + radius; x++) {
                    pos.set(section.minBlockX() + x, section.minBlockY() + y,
                            section.minBlockZ() + z);
                    var biome = mc.level.getBiome(pos).value();
                    out.integer(biome.getGrassColor(pos.getX(), pos.getZ()));
                    out.integer(biome.getFoliageColor());
                    out.integer(biome.getDryFoliageColor());
                    out.integer(biome.getWaterColor());
                }
        }
    }
}
