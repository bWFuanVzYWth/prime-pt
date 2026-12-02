package dev.laser.primept.benchmixin;

import dev.laser.primept.bench.WorldProfile;
import java.lang.foreign.*;
import java.nio.ByteBuffer;
import java.nio.file.Path;
import org.spongepowered.asm.mixin.*;
import org.spongepowered.asm.mixin.injection.*;
import org.spongepowered.asm.mixin.injection.callback.*;

@Mixin(targets = "dev.laser.primept.LiveNative", remap = false)
abstract class WorldFrame implements WorldProfile.Owner {
    @Shadow @Final private Arena arena;
    @Shadow @Final private Path dll;
    @Shadow @Final private MemorySegment app;
    @Unique private WorldProfile sample;
    @Unique private long planStart, responseStart, eventStart;
    @Inject(method = "<init>", at = @At("RETURN"))
    private void attach(CallbackInfo ci) {
        sample = new WorldProfile(arena, dll, app);
    }
    @Override
    public WorldProfile profile() {
        return sample;
    }
    @Inject(method = "plan", at = @At("HEAD"))
    private void planBegin(CallbackInfoReturnable<Long> ci) {
        planStart = System.nanoTime();
    }
    @Inject(method = "plan", at = @At("RETURN"))
    private void planEnd(CallbackInfoReturnable<Long> ci) {
        sample.plan(System.nanoTime() - planStart);
    }
    @Inject(method = "sections", at = @At("HEAD"))
    private void responseBegin(CallbackInfo ci) {
        responseStart = System.nanoTime();
    }
    @Inject(method = "sections", at = @At("RETURN"))
    private void responseEnd(ByteBuffer packet, CallbackInfo ci) {
        sample.response(System.nanoTime() - responseStart, packet.remaining(),
                        packet.getLong(packet.position()) != 0);
    }
    @Inject(method = "terrainChanged", at = @At("HEAD"))
    private void eventBegin(CallbackInfo ci) {
        eventStart = System.nanoTime();
    }
    @Inject(method = "terrainChanged", at = @At("RETURN"))
    private void eventEnd(CallbackInfo ci) {
        sample.event(System.nanoTime() - eventStart);
    }
    @Inject(method = "frame", at = @At("HEAD"))
    private void drawBegin(CallbackInfoReturnable<Boolean> ci) {
        sample.beginDraw();
    }
    @Inject(method = "frame", at = @At("RETURN"))
    private void drawEnd(CallbackInfoReturnable<Boolean> ci) throws Throwable {
        sample.endDraw();
    }
}
