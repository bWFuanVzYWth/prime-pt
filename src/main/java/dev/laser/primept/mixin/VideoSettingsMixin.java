package dev.laser.primept.mixin;
import dev.laser.primept.ClientSession;
import dev.laser.primept.DisplaySettings;
import net.minecraft.client.Options;
import net.minecraft.client.gui.screens.Screen;
import net.minecraft.client.gui.screens.options.*;
import net.minecraft.network.chat.Component;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.*;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

@Mixin(VideoSettingsScreen.class)
abstract class VideoSettingsMixin extends OptionsSubScreen {
    protected VideoSettingsMixin(Screen parent, Options options, Component title) {
        super(parent, options, title);
    }
    @Inject(method = "addOptions()V", at = @At("HEAD"))
    private void primept$option(CallbackInfo ci) {
        list.addBig(ClientSession.OPTION);
        list.addBig(ClientSession.DLSS_QUALITY);
        list.addBig(ClientSession.OMM);
        list.addBig(ClientSession.SER);
        list.addBig(ClientSession.BUILD_BUDGET);
        var display = ((DisplaySettings.Owner)options).primept$displaySettings();
        list.addBig(display.hue);
        list.addBig(display.saturation);
        list.addBig(display.bloom);
        list.addBig(display.viewFog);
        var solar = ((DisplaySettings.Owner)options).primept$solarSettings();
        list.addBig(solar.latitude);
        list.addBig(solar.longitude);
    }
}
