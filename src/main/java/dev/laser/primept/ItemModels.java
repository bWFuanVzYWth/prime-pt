package dev.laser.primept;

import com.mojang.blaze3d.vertex.PoseStack;
import java.nio.ByteBuffer;
import java.util.*;
import net.minecraft.client.Minecraft;
import net.minecraft.client.model.geom.builders.UVPair;
import net.minecraft.client.renderer.*;
import net.minecraft.client.renderer.entity.ItemEntityRenderer;
import net.minecraft.client.renderer.entity.state.ItemEntityRenderState;
import net.minecraft.client.renderer.item.ItemStackRenderState;
import net.minecraft.client.renderer.state.level.*;
import net.minecraft.client.renderer.texture.TextureAtlas;
import net.minecraft.client.resources.model.geometry.*;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.world.entity.HumanoidArm;
import net.minecraft.world.item.*;
import net.minecraft.world.phys.Vec3;

/** 资源代内预建物品四边形。逐帧沿用原版提交姿态，按物品编号直接索引，不上传几何。 */
final class ItemModels implements SubmitNodeCollector {
    private record Part(ItemQuads layer, int tint, int light, int geometry, int skin) {}
    private final Part[][] parts = new Part[BuiltInRegistries.ITEM.size()][];
    private final PoseStack poses = new PoseStack();
    private final List<ItemQuads> firstPersonLayers = new ArrayList<>();
    private final org.joml.Matrix4f cameraToWorld = new org.joml.Matrix4f();
    private TerrainPacket resources;
    private Map<ByteBuffer, Integer> geometry;
    private List<Part> building;
    private int firstPart, firstSkin;
    private DynamicCapture frame;
    private ItemStack single = ItemStack.EMPTY, main = ItemStack.EMPTY, off = ItemStack.EMPTY;
    private HumanoidArm mainArm = HumanoidArm.RIGHT;
    private net.minecraft.client.model.EntityModel heldModel;
    @SuppressWarnings({"rawtypes", "unchecked"})
    private final net.minecraft.client.renderer.entity.layers.ItemInHandLayer heldLayer =
        new net.minecraft.client.renderer.entity.layers.ItemInHandLayer(
            new net.minecraft.client.renderer.entity.RenderLayerParent() {
                public net.minecraft.client.model.EntityModel getModel() {
                    return heldModel;
                }
                public net.minecraft.resources.Identifier getTextureLocation(
                    net.minecraft.client.renderer.entity.state.EntityRenderState state) {
                    throw new UnsupportedOperationException(
                        "item layer does not query entity texture");
                }
            });

    ItemModels(Minecraft mc, TerrainPacket resources, LivingModels living) {
        this.resources = resources;
        firstPart = living.nextPart;
        firstSkin = living.nextSkin;
        // 零宽皮肤引用宿主图集，不复制纹理；方块与物品继续消费同一代 MERS 与动画时钟。
        for (int source : new int[] {0, 2}) {
            resources.integer(3);
            resources.integer(firstSkin + source / 2);
            resources.integer(source);
        }
        geometry = new HashMap<>();
        var state = new ItemStackRenderState();
        for (var item : BuiltInRegistries.ITEM) {
            building = new ArrayList<>();
            for (var context : new ItemDisplayContext[] {
                     ItemDisplayContext.GROUND, ItemDisplayContext.FIRST_PERSON_RIGHT_HAND,
                     ItemDisplayContext.FIRST_PERSON_LEFT_HAND,
                     ItemDisplayContext.THIRD_PERSON_RIGHT_HAND,
                     ItemDisplayContext.THIRD_PERSON_LEFT_HAND}) {
                mc.getItemModelResolver().updateForTopItem(state, new ItemStack(item), context,
                                                           mc.level, mc.player, 0);
                state.submit(poses, this, 0, 0, 0);
            }
            parts[Item.getId(item)] = building.toArray(Part[] ::new);
        }
        building = null;
        geometry = null;
        this.resources = null;
    }

    private void register(ItemQuads layer) {
        for (var part : building)
            if (part.layer.equals(layer))
                return;
        var groups = new TreeSet<Integer>();
        for (var q : layer.all()) {
            int source = source(q);
            if (source >= 0)
                groups.add((q.materialInfo().tintIndex() + 1) * 4 + source);
        }
        for (int group : groups) {
            int source = group % 4, tint = group / 4 - 1;
            var quads =
                layer.all()
                    .stream()
                    .filter(q -> source(q) == source && q.materialInfo().tintIndex() == tint)
                    .toList();
            int start = resources.size(), light = 0;
            resources.integer(4);
            resources.integer(firstPart + geometry.size());
            resources.integer(source);
            resources.integer(quads.size());
            for (var q : quads) {
                light = Math.max(light, q.materialInfo().lightEmission());
                for (int i = 0; i < 4; i++) {
                    var pos = q.position(i);
                    resources.scalar(pos.x());
                    resources.scalar(pos.y());
                    resources.scalar(pos.z());
                    resources.scalar(UVPair.unpackU(q.packedUV(i)));
                    resources.scalar(UVPair.unpackV(q.packedUV(i)));
                }
            }
            int id = firstPart + resources.internRecord(start, geometry);
            building.add(new Part(layer, tint, light, id, firstSkin + source / 2));
        }
    }
    private static int source(BakedQuad quad) {
        var atlas = quad.materialInfo().sprite().atlasLocation();
        return atlas.equals(TextureAtlas.LOCATION_BLOCKS) ? 0
        : atlas.equals(TextureAtlas.LOCATION_ITEMS)       ? 2
                                                          : -1;
    }

    @Override
    public void submitItem(PoseStack pose, ItemDisplayContext context, int light, int overlay,
                           int outline, int[] tints, ItemQuads quads,
                           ItemStackRenderState.FoilType foil) {
        if (resources != null) {
            register(quads);
            return;
        }
        if (frame == null)
            return;
        var stack = (context == ItemDisplayContext.GROUND || context == ItemDisplayContext.FIXED)
                        ? single
                    : context.leftHand() == (mainArm == HumanoidArm.LEFT) ? main
                                                                          : off;
        if (stack.isEmpty())
            return;
        var known = parts[Item.getId(stack.getItem())];
        int intrinsic = stack.getItem() instanceof BlockItem block
                            ? block.getBlock().defaultBlockState().getLightEmission()
                            : 0;
        boolean captured = false;
        for (var part : known) {
            if (!part.layer.equals(quads))
                continue;
            int index = part.tint;
            int tint = index >= 0 && index < tints.length ? tints[index] : -1;
            frame.bone(part.geometry, part.skin, tint, pose.last().pose(),
                       Math.max(intrinsic, part.light));
            captured = true;
        }
        if (captured && (context == ItemDisplayContext.FIRST_PERSON_LEFT_HAND ||
                         context == ItemDisplayContext.FIRST_PERSON_RIGHT_HAND))
            firstPersonLayers.add(quads);
        if (captured && framed != null)
            framed.markItem(quads);
    }

    // 这里只收集物品。原版手臂和特殊模型不得写进未消费的栅格提交队列。
    @Override
    public <S> void submitModel(net.minecraft.client.model.Model<? super S> model, S state,
                                PoseStack pose,
                                net.minecraft.client.renderer.rendertype.RenderType type, int light,
                                int overlay, int tint,
                                net.minecraft.client.renderer.texture.UvMapping uv, int outline) {
    }

    @Override
    public OrderedSubmitNodeCollector order(int order) {
        return this;
    }
    @Override
    public void submitShadow(
        PoseStack pose, float radius,
        java.util.List<net.minecraft.client.renderer.entity.state.EntityRenderState.ShadowPiece>
            pieces) {
    }
    @Override
    public void submitNameTag(PoseStack pose, Vec3 offset, int light,
                              net.minecraft.network.chat.Component name, boolean seeThrough,
                              int outline, CameraRenderState camera) {
    }
    @Override
    public void submitText(PoseStack pose, float x, float y,
                           net.minecraft.util.FormattedCharSequence text, boolean shadow,
                           net.minecraft.client.gui.Font.DisplayMode mode, int color,
                           int background, int light, int outline) {
    }
    @Override
    public void submitTextBackground(PoseStack pose, float x0, float y0, float x1, float y1,
                                     int color, net.minecraft.client.gui.Font.DisplayMode mode,
                                     int light) {
    }
    @Override
    public void submitFlame(PoseStack pose,
                            net.minecraft.client.renderer.entity.state.EntityRenderState state,
                            org.joml.Quaternionf rotation) {
    }
    @Override
    public void submitLeash(PoseStack pose, net.minecraft.client.renderer.entity.state
                                                .EntityRenderState.LeashState state) {
    }
    @Override
    public <S> void submitCrumblingOverlay(
        net.minecraft.client.model.Model<? super S> model, S state, PoseStack pose,
        net.minecraft.client.renderer.rendertype.RenderType type, int light, int overlay, int tint,
        net.minecraft.client.renderer.feature.ModelFeatureRenderer.CrumblingOverlay crumbling) {
    }
    @Override
    public void submitMovingBlock(PoseStack pose,
                                  net.minecraft.client.renderer.block.MovingBlockRenderState state,
                                  int outline) {
    }
    @Override
    public void submitBlockModel(
        PoseStack pose, net.minecraft.client.renderer.rendertype.RenderType type,
        java.util.List<net.minecraft.client.renderer.block.dispatch.BlockStateModelPart> parts,
        int[] tints, int light, int overlay, int outline) {
    }
    @Override
    public void submitBreakingBlockModel(
        PoseStack pose,
        java.util.List<net.minecraft.client.renderer.block.dispatch.BlockStateModelPart> parts,
        int stage, boolean cracks) {
    }
    @Override
    public void submitShapeOutline(PoseStack pose, net.minecraft.world.phys.shapes.VoxelShape shape,
                                   net.minecraft.client.renderer.rendertype.RenderType type,
                                   int color, float width, boolean highlighted) {
    }
    @Override
    public void submitCustomGeometry(PoseStack pose,
                                     net.minecraft.client.renderer.rendertype.RenderType type,
                                     SubmitNodeCollector.CustomGeometryRenderer renderer) {
    }
    @Override
    public void submitQuadParticleGroup(QuadParticleRenderState state) {
    }
    @Override
    public void submitGizmoPrimitives(
        net.minecraft.client.renderer.gizmos.DrawableGizmoPrimitives.Group group,
        CameraRenderState camera, boolean xray) {
    }

    void dropped(ItemEntityRenderer renderer, ItemEntityRenderState state, ItemStack stack,
                 Vec3 eye, CameraRenderState camera, DynamicCapture capture) {
        frame = capture;
        single = stack;
        poses.pushPose();
        poses.translate(state.x - eye.x, state.y - eye.y, state.z - eye.z);
        // 保留原版上下浮动、旋转与堆叠数量，不把环境方块光当作物品自身发光。
        renderer.submit(state, poses, this, camera);
        poses.popPose();
        single = ItemStack.EMPTY;
        frame = null;
    }

    private WorldFeatures framed;
    void framed(net.minecraft.client.renderer.entity.ItemFrameRenderer<?> renderer,
                net.minecraft.client.renderer.entity.state.ItemFrameRenderState state,
                ItemStack stack, Vec3 eye, CameraRenderState camera, DynamicCapture capture,
                WorldFeatures features) {
        if (stack.isEmpty())
            return;
        frame = capture;
        framed = features;
        single = stack;
        var offset = renderer.getRenderOffset(state);
        poses.pushPose();
        try {
            poses.translate(state.x - eye.x + offset.x, state.y - eye.y + offset.y,
                            state.z - eye.z + offset.z);
            renderer.submit(state, poses, this, camera);
        } finally {
            poses.popPose();
            single = ItemStack.EMPTY;
            framed = null;
            frame = null;
        }
    }

    @SuppressWarnings({"rawtypes", "unchecked"})
    void held(net.minecraft.client.model.EntityModel model,
              net.minecraft.client.renderer.entity.state.LivingEntityRenderState state,
              PoseStack pose, DynamicCapture capture) {
        if (!(state instanceof
              net.minecraft.client.renderer.entity.state.ArmedEntityRenderState armed) ||
            !(model instanceof net.minecraft.client.model.ArmedModel))
            return;
        heldModel = model;
        frame = capture;
        mainArm = armed.mainArm;
        main = mainArm == HumanoidArm.RIGHT ? armed.rightHandItemStack : armed.leftHandItemStack;
        off = mainArm == HumanoidArm.RIGHT ? armed.leftHandItemStack : armed.rightHandItemStack;
        heldLayer.submit(pose, this, 0, armed, 0, 0);
        main = off = ItemStack.EMPTY;
        frame = null;
        heldModel = null;
    }

    void hands(PlayerRenderState player, CameraRenderState camera, float ticks,
               DynamicCapture capture) {
        firstPersonLayers.clear();
        var mc = Minecraft.getInstance();
        if (!mc.options.getCameraType().isFirstPerson() || mc.player.isSpectator() ||
            !player.hasPlayer)
            return;
        frame = capture;
        main = player.firstPersonHandsAndItems.mainHandItem;
        off = player.firstPersonHandsAndItems.offHandItem;
        mainArm = mc.player.getMainArm();
        poses.pushPose();
        camera.viewRotationMatrix.invert(cameraToWorld);
        poses.mulPose(cameraToWorld);
        mc.gameRenderer.firstPersonHandsAndItemsRenderer.submitHandsWithItems(
            ticks, poses, this, player, player.firstPersonHandsAndItems);
        poses.popPose();
        main = off = ItemStack.EMPTY;
        frame = null;
    }
    boolean capturedFirstPerson(ItemQuads quads) {
        return firstPersonLayers.contains(quads);
    }
}
