package dev.laser.primept.benchmixin;

import dev.laser.primept.bench.UploadBench;
import java.lang.foreign.*;
import java.nio.ByteBuffer;
import java.nio.file.Path;
import net.minecraft.core.BlockPos;
import org.spongepowered.asm.mixin.*;
import org.spongepowered.asm.mixin.injection.*;
import org.spongepowered.asm.mixin.injection.callback.*;

@Mixin(targets = "dev.laser.primept.LiveNative", remap = false)
abstract class NativeFrame implements UploadBench.Owner {
    @Shadow @Final private Arena arena;
    @Shadow @Final private Path dll;
    @Shadow @Final private MemorySegment app;
    @Shadow @Final ByteBuffer origin;
    @Shadow @Final ByteBuffer camera;
    @Unique private final org.joml.Matrix4f benchView = new org.joml.Matrix4f();
    @Unique private UploadBench measurement;

    @Inject(method = "<init>", at = @At("RETURN"))
    private void attach(CallbackInfo ci) throws Throwable {
        measurement = new UploadBench(arena, dll, app);
    }
    @Override
    public UploadBench uploadBench() {
        return measurement;
    }
    @ModifyVariable(method = {"plan", "frame"}, at = @At("HEAD"), argsOnly = true)
    private BlockPos fixedPosition(BlockPos ignored) {
        return measurement.center();
    }
    @Inject(method = "plan", at = @At("RETURN"))
    private void planned(CallbackInfoReturnable<Long> result) {
        measurement.request(origin.getInt(0), origin.getInt(4), origin.getInt(8),
                            result.getReturnValueJ());
    }
    @Inject(method = "sections", at = @At("HEAD"))
    private void countPacket(ByteBuffer packet, CallbackInfo ci) {
        measurement.recordPacket(packet.remaining());
    }
    @Inject(method = "frame", at = @At("HEAD"))
    private void begin(CallbackInfoReturnable<Integer> result) {
        camera.putDouble(0, 128.).putDouble(8, 128.).putDouble(16, 272.);
        benchView.get(24, camera);
        measurement.beginDraw();
    }
    @Inject(method = "frame", at = @At("RETURN"))
    private void drawn(CallbackInfoReturnable<Integer> result) throws Throwable {
        measurement.drawn(result.getReturnValueI() > 0);
    }
    @Inject(method = "terrainChanged", at = @At("HEAD"), cancellable = true)
    private void isolatedWorld(CallbackInfo ci) {
        ci.cancel();
    }
}
