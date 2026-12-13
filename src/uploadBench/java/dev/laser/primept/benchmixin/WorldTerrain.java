package dev.laser.primept.benchmixin;
import dev.laser.primept.bench.WorldProfile;
import java.io.IOException;
import net.minecraft.client.Minecraft;
import net.minecraft.core.BlockPos;
import org.spongepowered.asm.mixin.*;
import org.spongepowered.asm.mixin.injection.*;
import org.spongepowered.asm.mixin.injection.callback.*;
@Mixin(targets = "dev.laser.primept.TerrainBatch", remap = false)
abstract class WorldTerrain {
    @Unique private WorldProfile sample;
    @Inject(method = "update", at = @At("HEAD"))
    private void begin(Minecraft mc, @Coerce Object gpu, BlockPos player, int meshBudget,
                       CallbackInfoReturnable<Integer> ci) throws IOException {
        sample = ((WorldProfile.Owner)gpu).profile();
        if (meshBudget > 0)
            sample.begin(mc, player, meshBudget);
    }
    @Inject(method = "update", at = @At("RETURN"))
    private void end(CallbackInfoReturnable<Integer> ci) {
        sample.captured();
    }
}
