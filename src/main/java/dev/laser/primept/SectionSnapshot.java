package dev.laser.primept;

import java.util.*;
import net.minecraft.client.Minecraft;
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

// 模型部件按资源世代编号。section 提供原始状态与生物群系采样，位置相关的模型和颜色选择由 Rust
// 完成。
final class SectionSnapshot {
    final BlockStateModelSet models;
    private final FluidStateModelSet fluids;
    final TerrainPacket newStates = new TerrainPacket();

    private final IdentityHashMap<BlockStateModelPart, Integer> partIds = new IdentityHashMap<>();
    private static final Direction[] FACES = Direction.values();
    final TerrainPacket newParts = new TerrainPacket();

    SectionSnapshot(Minecraft mc) {
        models = mc.getModelManager().getBlockStateModelSet();
        fluids = mc.getModelManager().getFluidStateModelSet();
    }

    /** 在资源重载时读出原版状态、模型和流体表。 */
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

    private void writeStateInputs(BlockState state, int id) {
        var fluid = state.getFluidState();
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
        record Pending(BlockStateModel model, int weight) {}
        var pending = new java.util.ArrayDeque<Pending>();
        while (true) {
            if (model instanceof SingleVariant single) {
                newStates.integer(1);
                newStates.integer(partId(single.model));
            } else if (model instanceof WeightedVariants weighted) {
                newStates.integer(2);
                var entries = weighted.list.unwrap();
                newStates.integer(entries.size());
                for (var entry : entries.reversed())
                    pending.push(new Pending(entry.value(), entry.weight()));
            } else if (model instanceof MultiPartModel multi) {
                newStates.integer(3);
                var children = multi.shared.selectModels(state);
                newStates.integer(children.size());
                for (var child : children.reversed())
                    pending.push(new Pending(child, -1));
            } else {
                throw new IllegalArgumentException("Unsupported block model: " +
                                                   model.getClass().getName());
            }
            if (pending.isEmpty())
                return;
            var next = pending.pop();
            if (next.weight() >= 0)
                newStates.integer(next.weight());
            model = next.model();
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
}
