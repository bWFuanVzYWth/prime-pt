package dev.laser.primept;

import java.nio.ByteBuffer;
import net.minecraft.client.Minecraft;
import net.minecraft.client.renderer.entity.ItemEntityRenderer;
import net.minecraft.client.renderer.entity.LivingEntityRenderer;
import net.minecraft.client.renderer.entity.state.*;
import net.minecraft.client.renderer.state.level.*;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.EquipmentSlot;
import net.minecraft.world.entity.animal.sheep.Sheep;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.item.*;

/** 仅打进隔离回归包，使用原版资源与 renderer 检查真实模型捕获；不改变存档实体或背包。 */
public final class DynamicModelChecks {
    private static Object field(Object owner, String name) throws ReflectiveOperationException {
        var f = owner.getClass().getDeclaredField(name);
        f.setAccessible(true);
        return f.get(owner);
    }
    private static void require(boolean condition, String message) {
        if (!condition)
            throw new AssertionError(message);
    }
    /** 在首个 extract 完成后借用捕获器，退出前恢复原始帧流。 */
    @SuppressWarnings({"rawtypes", "unchecked"})
    public static void verify(DynamicCapture capture, CameraRenderState camera,
                              PlayerRenderState player) throws ReflectiveOperationException {
        var mc = Minecraft.getInstance();
        var bones = (TerrainPacket)field(capture, "bones");
        var saved = ByteBuffer.allocate(bones.size());
        saved.put(bones.bytes()).flip();
        var living = (LivingModels)field(capture, "living");
        var items = (ItemModels)field(capture, "items");
        var eye = mc.gameRenderer.mainCamera().position();
        var sheep = new Sheep(EntityTypes.SHEEP, mc.level);
        sheep.setId(-100);
        LivingEntityRenderer renderer =
            (LivingEntityRenderer)mc.getEntityRenderDispatcher().getRenderer(sheep);
        var state = (SheepRenderState)mc.getEntityRenderDispatcher().extractEntity(sheep, 0);
        state.isSheared = true;
        bones.clear();
        living.capture(renderer, state, eye, capture, items);
        int bare = bones.size();
        state.isSheared = false;
        state.woolColor = DyeColor.RED;
        bones.clear();
        living.capture(renderer, state, eye, capture, items);
        require(bones.size() > bare, "adult sheep wool was not captured");
        boolean colored = false;
        var stream = bones.bytes().order(java.nio.ByteOrder.LITTLE_ENDIAN);
        for (int i = 0; i < stream.remaining(); i += 64)
            colored |= stream.getInt(i + 8) == state.getWoolColor();
        require(colored, "sheep wool lost its dye tint");
        state.isBaby = true;
        bones.clear();
        living.capture(renderer, state, eye, capture, items);
        require(bones.size() > bare, "baby sheep wool was not captured");
        for (var item : new Item[] {Items.GLOWSTONE, Items.LANTERN, Items.BLAZE_ROD}) {
            var stack = new ItemStack(item);
            var drop = new ItemEntity(mc.level, eye.x, eye.y, eye.z + 2, stack);
            drop.setId(-101 - Item.getId(item));
            var dropRenderer = (ItemEntityRenderer)mc.getEntityRenderDispatcher().getRenderer(drop);
            var dropState =
                (ItemEntityRenderState)mc.getEntityRenderDispatcher().extractEntity(drop, 0);
            bones.clear();
            items.dropped(dropRenderer, dropState, stack, eye, camera, capture);
            require(bones.size() > 0, "dropped item has no captured model: " + item);
        }
        var zombie =
            new net.minecraft.world.entity.monster.zombie.Zombie(EntityTypes.ZOMBIE, mc.level);
        zombie.setId(-102);
        LivingEntityRenderer zombieRenderer =
            (LivingEntityRenderer)mc.getEntityRenderDispatcher().getRenderer(zombie);
        var unarmed =
            (LivingEntityRenderState)mc.getEntityRenderDispatcher().extractEntity(zombie, 0);
        bones.clear();
        living.capture(zombieRenderer, unarmed, eye, capture, items);
        int body = bones.size();
        zombie.setItemSlot(EquipmentSlot.MAINHAND, new ItemStack(Items.GLOWSTONE));
        var armed =
            (LivingEntityRenderState)mc.getEntityRenderDispatcher().extractEntity(zombie, 0);
        bones.clear();
        living.capture(zombieRenderer, armed, eye, capture, items);
        require(bones.size() > body, "third-person held item has no captured model");
        var hands = player.firstPersonHandsAndItems;
        var main = hands.mainHandItem;
        var off = hands.offHandItem;
        ByteBuffer extra = null;
        try {
            hands.mainHandItem = new ItemStack(Items.GLOWSTONE);
            hands.offHandItem = new ItemStack(Items.LANTERN);
            mc.getItemModelResolver().updateForLiving(
                hands.mainHandRenderState, hands.mainHandItem,
                mc.player.getMainArm() == net.minecraft.world.entity.HumanoidArm.RIGHT
                    ? ItemDisplayContext.FIRST_PERSON_RIGHT_HAND
                    : ItemDisplayContext.FIRST_PERSON_LEFT_HAND,
                mc.player);
            mc.getItemModelResolver().updateForLiving(
                hands.offHandRenderState, hands.offHandItem,
                mc.player.getMainArm() == net.minecraft.world.entity.HumanoidArm.RIGHT
                    ? ItemDisplayContext.FIRST_PERSON_LEFT_HAND
                    : ItemDisplayContext.FIRST_PERSON_RIGHT_HAND,
                mc.player);
            bones.clear();
            items.hands(player, camera, 0, capture);
            require(bones.size() > 0, "first-person held items have no captured model");
            extra = ByteBuffer.allocate(bones.size());
            extra.put(bones.bytes()).flip();
        } finally {
            hands.mainHandItem = main;
            hands.offHandItem = off;
            // 隔离宿主背包为空；重建而非保留测试物品的可变 render state。
            hands.mainHandRenderState.clear();
            hands.offHandRenderState.clear();
            bones.clear();
            bones.append(saved);
        }
        // 将测试手持物交给原生端绘制一帧，实际消费 ITEM SBT、图集皮肤和发光提案。
        var packet = (TerrainPacket)field(capture, "packet");
        int originalBoneBytes = packet.bytes().order(java.nio.ByteOrder.LITTLE_ENDIAN).getInt(32);
        packet.patch(32, originalBoneBytes + extra.remaining());
        packet.append(extra);
        System.out.println("Verified dynamic models: adult/baby/sheared/dyed sheep, 3 drops, "
                           + "both held-item paths");
    }
}
