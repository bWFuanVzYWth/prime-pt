package dev.laser.primept.benchmixin;

import dev.laser.primept.bench.UploadBench;
import java.io.IOException;
import net.minecraft.client.Minecraft;
import net.minecraft.client.multiplayer.ClientChunkCache;
import net.minecraft.core.BlockPos;
import net.minecraft.world.level.chunk.LevelChunk;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import org.spongepowered.asm.mixin.*;
import org.spongepowered.asm.mixin.injection.*;
import org.spongepowered.asm.mixin.injection.callback.*;

@Mixin(targets = "dev.laser.primept.TerrainBatch", remap = false)
abstract class TerrainSource {
    @Unique private UploadBench measurement;
    @Inject(method = "update", at = @At("HEAD"))
    private void begin(Minecraft mc, @Coerce Object gpu, BlockPos player, int budget,
                       CallbackInfoReturnable<Integer> result) throws IOException {
        measurement = ((UploadBench.Owner)gpu).uploadBench();
        if (budget > 0)
            measurement.beginFrame();
    }
    @Inject(method = "update", at = @At("RETURN"))
    private void end(CallbackInfoReturnable<Integer> result) {
        measurement.endCapture();
    }
    @Inject(method = "advance", at = @At("HEAD"), cancellable = true)
    private void warm(Minecraft mc, @Coerce Object gpu, BlockPos pos, int settings, boolean reload,
                      CallbackInfoReturnable<Boolean> result) {
        if (!reload && !measurement.loading())
            result.setReturnValue(false);
    }
    @Redirect(
        method = "advance",
        at = @At(value = "INVOKE",
                 target = "Lnet/minecraft/client/multiplayer/ClientChunkCache;getChunk(IILnet/"
                          + "minecraft/world/level/chunk/status/ChunkStatus;Z)Lnet/minecraft/world/"
                          + "level/chunk/LevelChunk;"))
    private LevelChunk
    fixture(ClientChunkCache source, int x, int z, ChunkStatus status, boolean create) {
        return measurement.column(x, z);
    }
}
