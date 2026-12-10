package dev.laser.primept.mixin;

import com.mojang.brigadier.CommandDispatcher;
import dev.laser.primept.PtCommands;
import net.minecraft.client.Minecraft;
import net.minecraft.client.multiplayer.ClientPacketListener;
import net.minecraft.client.multiplayer.ClientSuggestionProvider;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Shadow;
import org.spongepowered.asm.mixin.Unique;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;

@Mixin(ClientPacketListener.class)
abstract class PtCommandsMixin {
    @Shadow public abstract ClientSuggestionProvider getSuggestionsProvider();

    @Unique
    private final CommandDispatcher<ClientSuggestionProvider> primept$localCommands =
        PtCommands.create(Minecraft.getInstance().options);
    @Unique private CommandDispatcher<ClientSuggestionProvider> primept$suggestionTree;

    @Inject(method = "getCommands", at = @At("RETURN"))
    private void primept$suggestions(
        CallbackInfoReturnable<CommandDispatcher<ClientSuggestionProvider>> callback) {
        var dispatcher = callback.getReturnValue();
        if (dispatcher != primept$suggestionTree) {
            dispatcher.getRoot().addChild(primept$localCommands.getRoot().getChild("pt"));
            primept$suggestionTree = dispatcher;
        }
    }

    @Inject(method = "sendCommand", at = @At("HEAD"), cancellable = true)
    private void primept$command(String command, CallbackInfo callback) {
        if (PtCommands.execute(primept$localCommands, getSuggestionsProvider(), command))
            callback.cancel();
    }
}
