package dev.laser.primept.mixin;
import dev.laser.primept.ClientSession;
import net.minecraft.client.multiplayer.ClientChunkCache;
import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.protocol.game.ClientboundLevelChunkPacketData;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.chunk.LevelChunk;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.*;
import org.spongepowered.asm.mixin.injection.callback.*;

@Mixin(ClientChunkCache.class)
abstract class ChunkUpdatesMixin {
    @Inject(method = "replaceWithPacketData", at = @At("RETURN"))
    private void primept$loaded(int x, int z, ClientboundLevelChunkPacketData data,
                                CallbackInfoReturnable<LevelChunk> ci) {
        if (ci.getReturnValue() != null)
            ClientSession.columnChanged(x, z, true);
    }
    @Inject(method = "drop", at = @At("RETURN"))
    private void primept$dropped(ChunkPos pos, CallbackInfo ci) {
        ClientSession.columnChanged(pos.x(), pos.z(), false);
    }
    @Inject(method = "replaceBiomes", at = @At("RETURN"))
    private void primept$biomes(int x, int z, FriendlyByteBuf data, CallbackInfo ci) {
        ClientSession.columnChanged(x, z, true);
    }
}
