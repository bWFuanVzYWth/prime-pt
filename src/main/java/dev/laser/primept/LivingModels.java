package dev.laser.primept;

import com.mojang.blaze3d.platform.NativeImage;
import com.mojang.blaze3d.vertex.PoseStack;
import java.nio.*;
import java.util.*;
import net.minecraft.client.Minecraft;
import net.minecraft.client.model.geom.ModelPart;
import net.minecraft.client.renderer.entity.LivingEntityRenderer;
import net.minecraft.client.renderer.entity.state.AvatarRenderState;
import net.minecraft.client.renderer.entity.state.LivingEntityRenderState;
import net.minecraft.resources.Identifier;
import net.minecraft.world.entity.Pose;
import net.minecraft.world.entity.player.PlayerModelType;
import net.minecraft.world.phys.Vec3;

/** 对应 26.3 LivingEntityRenderer.submit 的基础模型。模型代内每个部件和皮肤只传一次。 */
final class LivingModels {
    private final IdentityHashMap<ModelPart, Integer> parts = new IdentityHashMap<>();
    private final Map<Identifier, Integer> skins = new HashMap<>();
    private final PoseStack poses = new PoseStack();
    private final net.minecraft.client.model.animal.sheep.SheepFurModel adultWool, babyWool;
    final int nextPart, nextSkin;
    private final int adultWoolSkin, babyWoolSkin, wideSkin, slimSkin;

    LivingModels(TerrainPacket resources) throws java.io.IOException {
        resources.integer(0);
        var mc = Minecraft.getInstance();
        var dispatcher = mc.getEntityRenderDispatcher();
        var renderers = new ArrayList<net.minecraft.client.renderer.entity.EntityRenderer<?, ?>>(
            dispatcher.renderers.values());
        renderers.addAll(dispatcher.playerRenderers.values());
        renderers.addAll(dispatcher.mannequinRenderers.values());
        var geometrySlots = new HashMap<ByteBuffer, Integer>();
        adultWool = new net.minecraft.client.model.animal.sheep.SheepFurModel(
            mc.getEntityModels().bakeLayer(net.minecraft.client.model.geom.ModelLayers.SHEEP_WOOL));
        babyWool = new net.minecraft.client.model.animal.sheep.SheepFurModel(
            mc.getEntityModels().bakeLayer(
                net.minecraft.client.model.geom.ModelLayers.SHEEP_BABY_WOOL));
        for (var model : List.of(adultWool, babyWool))
            for (var part : model.root().getAllParts())
                geometry(part, resources, geometrySlots);
        for (var entry : renderers) if(entry instanceof LivingEntityRenderer<?,?,?> renderer){
                for (var part : renderer.getModel().root().getAllParts())
                    geometry(part, resources, geometrySlots);
            if(renderer instanceof net.minecraft.client.renderer.entity.AgeableMobRenderer<?,?,?> ageable){
                for (var part : ageable.adultModel.root().getAllParts())
                    geometry(part, resources, geometrySlots);
                for (var part : ageable.babyModel.root().getAllParts())
                    geometry(part, resources, geometrySlots);
            }
            }
        nextPart = geometrySlots.size();
        var textures = mc.getResourceManager().listResources("textures/entity",
                                                             key -> key.getPath().endsWith(".png"));
        var skinSlots = new HashMap<ByteBuffer, Integer>();
        for (var entry : textures.entrySet()) {
            try (var stream = entry.getValue().open(); var image = NativeImage.read(stream)) {
                int start = resources.size();
                resources.integer(2);
                resources.integer(skinSlots.size());
                resources.integer(image.getWidth());
                resources.integer(image.getHeight());
                for (int pixel : image.getPixelsABGR())
                    resources.integer(pixel);
                skins.put(entry.getKey(), resources.internRecord(start, skinSlots));
            }
        }
        nextSkin = skinSlots.size();
        wideSkin = skins.getOrDefault(
            Identifier.withDefaultNamespace("textures/entity/player/wide/steve.png"), -1);
        slimSkin = skins.getOrDefault(
            Identifier.withDefaultNamespace("textures/entity/player/slim/alex.png"), wideSkin);
        adultWoolSkin = skins.getOrDefault(
            Identifier.withDefaultNamespace("textures/entity/sheep/sheep_wool.png"), -1);
        babyWoolSkin = skins.getOrDefault(
            Identifier.withDefaultNamespace("textures/entity/sheep/sheep_wool_baby.png"), -1);
    }
    private void geometry(ModelPart part, TerrainPacket resources, Map<ByteBuffer, Integer> slots) {
        if (parts.containsKey(part))
            return;
        int count = 0;
        for (var cube : part.cubes)
            count += cube.polygons.length;
        if (count == 0) {
            parts.put(part, -1);
            return;
        }
        int start = resources.size();
        resources.integer(1);
        resources.integer(slots.size());
        resources.integer(count);
        for (var cube : part.cubes)
            for (var polygon : cube.polygons)
                for (var v : polygon.vertices()) {
                    resources.scalar(v.worldX());
                    resources.scalar(v.worldY());
                    resources.scalar(v.worldZ());
                    resources.scalar(Float.isFinite(v.u()) ? v.u() : 0);
                    resources.scalar(Float.isFinite(v.v()) ? v.v() : 0);
                }
        parts.put(part, resources.internRecord(start, slots));
    }
    private void visit(ModelPart part, int texture, int tint, DynamicCapture frame) {
        var parents = new java.util.ArrayDeque<java.util.Iterator<ModelPart>>();
        while (true) {
            if (part.visible) {
                poses.pushPose();
                part.translateAndRotate(poses);
                if (!part.skipDraw) {
                    int id = parts.getOrDefault(part, -1);
                    if (id >= 0)
                        frame.bone(id, texture, tint, poses.last().pose());
                }
                parents.push(part.children.values().iterator());
            }
            while (!parents.isEmpty() && !parents.peek().hasNext()) {
                parents.pop();
                poses.popPose();
            }
            if (parents.isEmpty())
                return;
            part = parents.peek().next();
        }
    }
    @SuppressWarnings({"unchecked", "rawtypes"})
    void capture(LivingEntityRenderer renderer, LivingEntityRenderState state, Vec3 eye,
                 DynamicCapture frame, ItemModels items) {
        if (state.isInvisible)
            return;
        // 下载的皮肤不在资源包目录内。保留原版模型宽度、姿态与物品，避免整个人物消失。
        int fallback = state instanceof AvatarRenderState avatar
                           ? (avatar.skin.model() == PlayerModelType.SLIM ? slimSkin : wideSkin)
                           : -1;
        int texture = skins.getOrDefault(renderer.getTextureLocation(state), fallback);
        if (texture < 0)
            return;
        var offset = renderer.getRenderOffset(state);
        poses.pushPose();
        poses.translate(state.x - eye.x + offset.x, state.y - eye.y + offset.y,
                        state.z - eye.z + offset.z);
        if (state.hasPose(Pose.SLEEPING) && state.bedOrientation != null) {
            float d = state.eyeHeight - 0.1f;
            poses.translate(-state.bedOrientation.getStepX() * d, 0,
                            -state.bedOrientation.getStepZ() * d);
        }
        poses.scale(state.scale, state.scale, state.scale);
        renderer.setupRotations(state, poses, state.bodyRot, state.scale);
        poses.scale(-1, -1, 1);
        renderer.scale(state, poses);
        poses.translate(0, -1.501f, 0);
        var model = renderer.getModel();
        if (renderer instanceof net.minecraft.client.renderer.entity.AgeableMobRenderer ageable)
            model = state.isBaby ? ageable.babyModel : ageable.adultModel;
        model.setupAnim(state);
        visit(model.root(), texture, renderer.getModelTint(state), frame);
        items.held(model, state, poses, frame);
        if (state instanceof net.minecraft.client.renderer.entity.state.SheepRenderState sheep &&
            !sheep.isSheared) {
            var wool = sheep.isBaby ? babyWool : adultWool;
            int skin = sheep.isBaby ? babyWoolSkin : adultWoolSkin;
            if (skin >= 0) {
                wool.setupAnim(sheep);
                visit(wool.root(), skin, sheep.getWoolColor(), frame);
            }
        }
        poses.popPose();
    }
}
