package dev.laser.primept.mixin;

import dev.laser.primept.ClientSession;
import dev.laser.primept.ClientSession.TerrainEvent;
import net.minecraft.client.multiplayer.ClientLevel;
import net.minecraft.core.BlockPos;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.block.state.BlockState;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.*;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

@Mixin(ClientLevel.class)
abstract class WorldUpdatesMixin {
    @Inject(method = "setBlocksDirty", at = @At("HEAD"))
    private void primept$blockChanged(BlockPos pos, BlockState before, BlockState after,
                                      CallbackInfo ci) {
        if (before != after)
            ClientSession.terrainChanged(TerrainEvent.BLOCK_CHANGED, pos.getX(), pos.getY(),
                                         pos.getZ());
    }

    @Inject(method = "onChunkLoaded", at = @At("RETURN"))
    private void primept$loaded(ChunkPos pos, CallbackInfo ci) {
        ClientSession.terrainChanged(TerrainEvent.COLUMN_LOADED, pos.x(), 0, pos.z());
    }
}
