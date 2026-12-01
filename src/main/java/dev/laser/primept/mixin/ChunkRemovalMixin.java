package dev.laser.primept.mixin;

import dev.laser.primept.ClientSession;
import dev.laser.primept.ClientSession.TerrainEvent;
import net.minecraft.client.multiplayer.ClientChunkCache;
import net.minecraft.world.level.chunk.LevelChunk;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.*;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

@Mixin(ClientChunkCache.Storage.class)
abstract class ChunkRemovalMixin {
    @Inject(method = "onChunkRemoved", at = @At("RETURN"))
    private void primept$removed(LevelChunk chunk, CallbackInfo ci) {
        var pos = chunk.getPos();
        ClientSession.terrainChanged(TerrainEvent.COLUMN_REMOVED, pos.x(), 0, pos.z());
    }
}
