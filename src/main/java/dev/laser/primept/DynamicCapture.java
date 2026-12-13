package dev.laser.primept;

import java.nio.*;
import net.minecraft.client.*;
import net.minecraft.client.particle.SingleQuadParticle;
import net.minecraft.client.renderer.culling.Frustum;
import net.minecraft.client.renderer.entity.ItemEntityRenderer;
import net.minecraft.client.renderer.entity.ItemFrameRenderer;
import net.minecraft.client.renderer.entity.LivingEntityRenderer;
import net.minecraft.client.renderer.entity.state.ItemEntityRenderState;
import net.minecraft.client.renderer.entity.state.ItemFrameRenderState;
import net.minecraft.client.renderer.entity.state.LivingEntityRenderState;
import net.minecraft.client.renderer.state.level.LevelRenderState;
import net.minecraft.client.renderer.texture.TextureAtlas;
import net.minecraft.core.BlockPos;
import net.minecraft.world.entity.Display;
import net.minecraft.world.entity.ExperienceOrb;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.decoration.ItemFrame;
import net.minecraft.world.entity.decoration.painting.Painting;
import net.minecraft.world.entity.item.FallingBlockEntity;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.entity.item.PrimedTnt;
import net.minecraft.world.entity.projectile.Projectile;
import net.minecraft.world.entity.vehicle.boat.AbstractBoat;
import net.minecraft.world.entity.vehicle.minecart.AbstractMinecart;
import net.minecraft.world.level.block.Block;

/** 每次提取覆盖上一帧。原版只在 extract 同步调用栈内向此缓冲写粒子。 */
public final class DynamicCapture {
    /** 标记一次仅取实体自身亮度的 renderer 查询。普通原版光照查询仍使用其实际环境。 */
    public static final class IntrinsicLightPos extends BlockPos.MutableBlockPos {}
    private final IntrinsicLightPos lightPos = new IntrinsicLightPos();
    private int boneLight;
    private static final ThreadLocal<DynamicCapture> collecting = new ThreadLocal<>();
    private final TerrainPacket blocks = new TerrainPacket(), particlesStream = new TerrainPacket(),
                                bones = new TerrainPacket();
    private final TerrainPacket packet = new TerrainPacket(true);
    private final Object modelSet, blockModels, atlas, itemAtlas;
    private final LivingModels living;
    private final ItemModels items;
    private final WorldFeatures features = new WorldFeatures();
    DynamicCapture(Minecraft mc, TerrainPacket resources) throws java.io.IOException {
        modelSet = mc.getEntityModels();
        blockModels = mc.getModelManager().getBlockStateModelSet();
        atlas = mc.getTextureManager().getTexture(TextureAtlas.LOCATION_BLOCKS).getTexture();
        itemAtlas = mc.getTextureManager().getTexture(TextureAtlas.LOCATION_ITEMS).getTexture();
        living = new LivingModels(resources);
        items = new ItemModels(mc, resources, living);
    }
    boolean matches(Minecraft mc) {
        return modelSet == mc.getEntityModels() &&
            blockModels == mc.getModelManager().getBlockStateModelSet() &&
            atlas == mc.getTextureManager().getTexture(TextureAtlas.LOCATION_BLOCKS).getTexture() &&
            itemAtlas ==
                mc.getTextureManager().getTexture(TextureAtlas.LOCATION_ITEMS).getTexture();
    }
    void bone(int part, int skin, int tint, org.joml.Matrix4f m) {
        bone(part, skin, tint, m, boneLight);
    }
    void bone(int part, int skin, int tint, org.joml.Matrix4f m, int light) {
        if (m.determinant3x3() == 0)
            return;
        bones.integer(part);
        bones.integer(skin);
        bones.integer(tint);
        bones.integer(light);
        bones.scalar(m.m30());
        bones.scalar(m.m31());
        bones.scalar(m.m32());
        bones.scalar(m.m00());
        bones.scalar(m.m01());
        bones.scalar(m.m02());
        bones.scalar(m.m10());
        bones.scalar(m.m11());
        bones.scalar(m.m12());
        bones.scalar(m.m20());
        bones.scalar(m.m21());
        bones.scalar(m.m22());
    }
    ByteBuffer bytes() {
        return packet.bytes();
    }
    boolean capturedFirstPerson(net.minecraft.client.resources.model.geometry.ItemQuads quads) {
        return items.capturedFirstPerson(quads);
    }
    void extract(Camera camera, float ticks, LevelRenderState level, boolean viewHands) {
        var cameraState = level.cameraRenderState;
        blocks.clear();
        particlesStream.clear();
        bones.clear();
        features.beginFrame();
        packet.clear();
        var mc = Minecraft.getInstance();
        var eye = camera.position();
        var frustum = camera.getCullFrustum();
        packet.coordinate(eye.x);
        packet.coordinate(eye.y);
        packet.coordinate(eye.z);
        var dispatcher = mc.getEntityRenderDispatcher();
        dispatcher.prepare(camera, mc.crosshairPickEntity);
        for (var entity : mc.level.entitiesForRendering()) {
            if (entity == camera.entity() && !camera.isDetached())
                continue;
            var entityRenderer = dispatcher.getRenderer(entity);
            lightPos.set(entity.blockPosition());
            boneLight = entityRenderer.getBlockLightLevel(entity, lightPos);
            int blockLight = entity instanceof FallingBlockEntity falling
                                 ? falling.getBlockState().getLightEmission()
                                 : boneLight;
            if (blockLight > 0 || entity instanceof FallingBlockEntity ||
                entity instanceof Painting || entity instanceof ItemEntity ||
                entity instanceof ItemFrame ||
                (entity instanceof LivingEntity equipped &&
                 (!equipped.getMainHandItem().isEmpty() || !equipped.getOffhandItem().isEmpty()))) {
                if (!entity.shouldRender(eye.x, eye.y, eye.z))
                    continue;
            } else if (!dispatcher.shouldRender(entity, frustum, eye.x, eye.y, eye.z, ticks)) {
                continue;
            }
            if(entityRenderer instanceof LivingEntityRenderer<?,?,?> renderer){
                var state = (LivingEntityRenderState)dispatcher.extractEntity(entity, ticks);
                living.capture(renderer, state, eye, this, items);
                continue;
            }
            if (entity instanceof ItemEntity drop && (Object)entityRenderer instanceof
                                                         ItemEntityRenderer renderer) {
                var state = (ItemEntityRenderState)dispatcher.extractEntity(entity, ticks);
                // 特殊模型（例如盾牌）没有物品面片模板。只在本次没有提交实例时走原版模型。
                int before = bones.size();
                items.dropped(renderer, state, drop.getItem(), eye, cameraState, this);
                if (bones.size() == before)
                    level.entityRenderStates.add(state);
                continue;
            }
            if (entity instanceof ItemFrame display && (Object)entityRenderer instanceof
                                                           ItemFrameRenderer<?> renderer) {
                var state = (ItemFrameRenderState)dispatcher.extractEntity(entity, ticks);
                items.framed(renderer, state, display.getItem(), eye, cameraState, this, features);
                level.entityRenderStates.add(state);
                continue;
            }
            if (entity instanceof Painting || entity instanceof AbstractBoat ||
                entity instanceof AbstractMinecart || entity instanceof ExperienceOrb ||
                entity instanceof PrimedTnt || entity instanceof Projectile ||
                entity instanceof Display) {
                level.entityRenderStates.add(dispatcher.extractEntity(entity, ticks));
                continue;
            }
            if (!(entity instanceof FallingBlockEntity block))
                continue;
            var pos = block.getPosition(ticks);
            var seed = block.getStartPos();
            blocks.integer(Block.getId(block.getBlockState()));
            blocks.integer(seed.getX());
            blocks.integer(seed.getY());
            blocks.integer(seed.getZ());
            blocks.scalar((float)(pos.x - eye.x - 0.5));
            blocks.scalar((float)(pos.y - eye.y));
            blocks.scalar((float)(pos.z - eye.z - 0.5));
        }
        if (viewHands)
            items.hands(level.playerRenderState, cameraState, ticks, this);
        collecting.set(this);
        try {
            mc.particleEngine.extract(level.particlesRenderState, new Frustum(frustum).offset(-3),
                                      camera, ticks);
        } finally {
            collecting.remove();
        }
        packet.integer(blocks.size());
        packet.integer(particlesStream.size());
        packet.integer(bones.size());
        packet.append(blocks.bytes());
        packet.append(particlesStream.bytes());
        packet.append(bones.bytes());
        features.capture(mc, camera, level, ticks, packet);
    }
    /** 仅在 Prime 的粒子提取范围内消费原版 billboard 提交。 */
    public static boolean billboard(SingleQuadParticle.Layer layer, float x, float y, float z,
                                    float qx, float qy, float qz, float qw, float scale, float u0,
                                    float u1, float v0, float v1, int color) {
        var capture = collecting.get();
        if (capture == null)
            return false;
        var atlas = layer.textureAtlasLocation();
        int index = atlas.equals(TextureAtlas.LOCATION_BLOCKS)      ? 0
                    : atlas.equals(TextureAtlas.LOCATION_PARTICLES) ? 1
                    : atlas.equals(TextureAtlas.LOCATION_ITEMS)     ? 2
                                                                    : -1;
        if (index >= 0 && scale > 0 && color >>> 24 >= 128) {
            var out = capture.particlesStream;
            out.integer(index);
            out.integer(color);
            out.scalar(u0);
            out.scalar(v0);
            out.scalar(u1);
            out.scalar(v1);
            out.scalar(x);
            out.scalar(y);
            out.scalar(z);
            out.scalar(qx);
            out.scalar(qy);
            out.scalar(qz);
            out.scalar(qw);
            out.scalar(scale);
        }
        return true;
    }
}
