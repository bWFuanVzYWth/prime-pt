package dev.laser.primept.mixin;

import dev.laser.primept.ClientSession;
import dev.laser.primept.ClientSession.TerrainEvent;
import net.minecraft.client.multiplayer.ClientChunkCache;
import net.minecraft.network.FriendlyByteBuf;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.*;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

@Mixin(ClientChunkCache.class)
abstract class ChunkUpdatesMixin {
    @Inject(method = "replaceBiomes",
            at = @At(value = "INVOKE",
                     target = "Lnet/minecraft/world/level/chunk/LevelChunk;replaceBiomes(Lnet/"
                              + "minecraft/network/FriendlyByteBuf;)V",
                     shift = At.Shift.AFTER))
    private void
    primept$biomes(int x, int z, FriendlyByteBuf data, CallbackInfo ci) {
        ClientSession.terrainChanged(TerrainEvent.BIOMES_CHANGED, x, 0, z);
    }
}
