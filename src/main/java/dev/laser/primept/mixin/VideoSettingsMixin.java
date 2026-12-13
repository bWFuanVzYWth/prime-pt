package dev.laser.primept.mixin;
import dev.laser.primept.PtSettings;
import net.minecraft.client.Options;
import net.minecraft.client.gui.components.Button;
import net.minecraft.client.gui.screens.ConfirmScreen;
import net.minecraft.client.gui.screens.Screen;
import net.minecraft.client.gui.screens.options.*;
import net.minecraft.network.chat.Component;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Unique;
import org.spongepowered.asm.mixin.injection.*;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

@Mixin(VideoSettingsScreen.class)
abstract class VideoSettingsMixin extends OptionsSubScreen {
    protected VideoSettingsMixin(Screen parent, Options options, Component title) {
        super(parent, options, title);
    }
    @Inject(method = "addOptions()V", at = @At("HEAD"))
    private void primept$option(CallbackInfo ci) {
        PtSettings.of(options).addOptions(list);
        var title = Component.translatable("primept.settings.reset");
        list.addBig(
            Button.builder(title, button -> primept$confirmReset(title)).width(310).build());
    }

    @Unique
    private void primept$confirmReset(Component title) {
        list.applyUnsavedChanges();
        minecraft.gui.setScreen(new ConfirmScreen(confirmed -> {
            if (confirmed)
                PtSettings.of(options).resetAll();
            minecraft.gui.setScreen(
                confirmed ? new VideoSettingsScreen(lastScreen, minecraft, options) : this);
        }, title, Component.translatable("primept.settings.reset.confirm")));
    }
}
