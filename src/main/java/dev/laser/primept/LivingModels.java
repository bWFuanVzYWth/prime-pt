package dev.laser.primept;

import com.mojang.blaze3d.platform.NativeImage;
import com.mojang.blaze3d.vertex.PoseStack;
import java.nio.*;
import java.util.*;
import net.minecraft.client.Minecraft;
import net.minecraft.client.model.geom.ModelPart;
import net.minecraft.client.renderer.entity.LivingEntityRenderer;
import net.minecraft.client.renderer.entity.state.LivingEntityRenderState;
import net.minecraft.resources.Identifier;
import net.minecraft.world.entity.Pose;
import net.minecraft.world.phys.Vec3;

/** 对应 26.3 LivingEntityRenderer.submit 的基础模型。模型代内每个部件和皮肤只传一次。 */
final class LivingModels {
    private final IdentityHashMap<ModelPart, Integer> parts = new IdentityHashMap<>();
    private final Map<Identifier, Integer> skins = new HashMap<>();
    private final PoseStack poses = new PoseStack();
    private int nextPart;
    LivingModels(TerrainPacket resources) throws java.io.IOException {
        resources.integer(0);
        var mc = Minecraft.getInstance();
        var dispatcher = mc.getEntityRenderDispatcher();
        var renderers = new ArrayList<net.minecraft.client.renderer.entity.EntityRenderer<?, ?>>(
            dispatcher.renderers.values());
        renderers.addAll(dispatcher.playerRenderers.values());
        renderers.addAll(dispatcher.mannequinRenderers.values());
        for (var entry : renderers) if(entry instanceof LivingEntityRenderer<?,?,?> renderer){
                for (var part : renderer.getModel().root().getAllParts())
                    geometry(part, resources);
            if(renderer instanceof net.minecraft.client.renderer.entity.AgeableMobRenderer<?,?,?> ageable){
                for (var part : ageable.adultModel.root().getAllParts())
                    geometry(part, resources);
                for (var part : ageable.babyModel.root().getAllParts())
                    geometry(part, resources);
            }
            }
        var textures = mc.getResourceManager().listResources("textures/entity",
                                                             key -> key.getPath().endsWith(".png"));
        for (var entry : textures.entrySet()) {
            try (var stream = entry.getValue().open(); var image = NativeImage.read(stream)) {
                int slot = skins.size();
                skins.put(entry.getKey(), slot);
                resources.integer(2);
                resources.integer(slot);
                resources.integer(image.getWidth());
                resources.integer(image.getHeight());
                for (int pixel : image.getPixelsABGR())
                    resources.integer(pixel);
            }
        }
    }
    private int geometry(ModelPart part, TerrainPacket resources) {
        var known = parts.get(part);
        if (known != null)
            return known;
        int count = 0;
        for (var cube : part.cubes)
            count += cube.polygons.length;
        int id = count == 0 ? -1 : nextPart++;
        parts.put(part, id);
        if (count == 0)
            return id;
        resources.integer(1);
        resources.integer(id);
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
        return id;
    }
    private void visit(ModelPart part, int texture, int tint, DynamicCapture frame) {
        if (!part.visible)
            return;
        poses.pushPose();
        part.translateAndRotate(poses);
        if (!part.skipDraw) {
            int id = parts.getOrDefault(part, -1);
            if (id >= 0)
                frame.bone(id, texture, tint, poses.last().pose());
        }
        for (var child : part.children.values())
            visit(child, texture, tint, frame);
        poses.popPose();
    }
    @SuppressWarnings({"unchecked", "rawtypes"})
    void capture(LivingEntityRenderer renderer, LivingEntityRenderState state, Vec3 eye,
                 DynamicCapture frame) {
        if (state.isInvisible)
            return;
        int texture = skins.getOrDefault(renderer.getTextureLocation(state), -1);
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
        poses.popPose();
    }
}
