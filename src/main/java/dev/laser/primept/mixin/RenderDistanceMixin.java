package dev.laser.primept.mixin;

import com.llamalad7.mixinextras.sugar.Local;
import dev.laser.primept.PtSettings;
import it.unimi.dsi.fastutil.longs.Long2ByteMap;
import net.minecraft.server.level.ChunkMap;
import net.minecraft.server.level.ChunkTaskPriorityQueue;
import net.minecraft.server.level.ChunkTracker;
import net.minecraft.server.level.DistanceManager;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Shadow;
import org.spongepowered.asm.mixin.Unique;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Constant;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.ModifyArg;
import org.spongepowered.asm.mixin.injection.ModifyConstant;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

// 这些服务端类只在本机集成服务器中生效。远程服务器仍自行决定发送范围。
@Mixin(ChunkMap.class)
abstract class RenderDistanceMixin {
    @ModifyArg(method = "setServerViewDistance",
               at = @At(value = "INVOKE", target = "Lnet/minecraft/util/Mth;clamp(III)I"),
               index = 2, allow = 1)
    private static int
    primept$viewLimit(int original) {
        return PtSettings.MAX_RENDER_DISTANCE;
    }
}

@Mixin(DistanceManager.class)
abstract class TicketDistanceMixin {
    @ModifyConstant(method = "<init>", constant = @Constant(intValue = 32), allow = 1)
    private static int primept$trackingLimit(int original) {
        return PtSettings.MAX_RENDER_DISTANCE;
    }
}

// 原版按最大视距传播距离，哪怕滑块只选了 12。将传播范围限制在当前视距内。
@Mixin(targets = "net.minecraft.server.level.DistanceManager$PlayerTicketTracker")
abstract class PlayerTicketRangeMixin extends ChunkTracker {
    @Shadow private int viewDistance;
    @Shadow public abstract void runAllUpdates();
    @Unique private int primept$radius;

    protected PlayerTicketRangeMixin(int levels, int perLevel, int total) {
        super(levels, perLevel, total);
    }

    @Override
    protected int computeLevelFromNeighbor(long from, long to, int level) {
        int next = super.computeLevelFromNeighbor(from, to, level);
        return next <= primept$radius ? next : levelCount - 1;
    }

    @Inject(method = "updateViewDistance", at = @At("HEAD"))
    private void primept$beginResize(int radius, CallbackInfo ci) {
        // 先按旧范围结清移动，再让原版遍历已跟踪的区块并增删加载票。
        runAllUpdates();
        primept$radius = radius;
    }

    @Inject(method = "updateViewDistance",
            at = @At(value = "INVOKE",
                     target = "Lnet/minecraft/server/level/"
                              + "DistanceManager$PlayerTicketTracker;onLevelChange(JIZZ)V"))
    private void
    primept$resize(int radius, CallbackInfo ci, @Local Long2ByteMap.Entry entry) {
        // 这里只排入距离更新，不在原版迭代中修改区块表。
        int distance = entry.getByteValue();
        if (distance > radius)
            checkNode(entry.getLongKey());
        else if (distance == viewDistance && radius > viewDistance)
            checkNeighborsAfterUpdate(entry.getLongKey(), distance, true);
    }
}

@Mixin(ChunkTaskPriorityQueue.class)
abstract class TicketPriorityMixin {
    // 加载票直接以距离排队，重新排序时还可能移动到 maxDistance + 2 的未跟踪槽。
    @ModifyConstant(method = "<clinit>", constant = @Constant(intValue = 2), allow = 1)
    private static int primept$queuePadding(int original) {
        return Math.max(original, PtSettings.MAX_RENDER_DISTANCE + 3 -
                                      net.minecraft.server.level.ChunkLevel.MAX_LEVEL);
    }
}
