package dev.laser.primept.mixin;
import dev.laser.primept.ClientSession;
import dev.laser.primept.DisplaySettings;
import dev.laser.primept.RenderSettings;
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
        var render = ((RenderSettings.Owner)options).primept$renderSettings();
        var display = ((DisplaySettings.Owner)options).primept$displaySettings();
        var solar = ((DisplaySettings.Owner)options).primept$solarSettings();

        list.addHeader(Component.translatable("primept.section.rendering"));
        list.addSmall(render.enabled, render.offline, render.dlss, ClientSession.DLSS_QUALITY,
                      render.vanillaRt);
        list.addHeader(Component.translatable("primept.section.sampling"));
        list.addSmall(render.balanceMis, render.linearRoulette, render.linearFresnel,
                      render.primarySplit, render.specularChain);
        list.addHeader(Component.translatable("primept.section.performance"));
        list.addSmall(ClientSession.OMM, ClientSession.SER, ClientSession.BUILD_BUDGET);
        list.addHeader(Component.translatable("primept.section.lighting"));
        list.addSmall(solar.latitude, solar.longitude, display.viewFog);
        list.addHeader(Component.translatable("primept.section.display"));
        list.addSmall(display.exposure, display.hue, display.saturation, display.bloom);
        var title = Component.translatable("primept.settings.reset");
        list.addBig(
            Button.builder(title, button -> primept$confirmReset(title)).width(310).build());
    }

    @Unique
    private void primept$confirmReset(Component title) {
        list.applyUnsavedChanges();
        minecraft.gui.setScreen(new ConfirmScreen(confirmed -> {
            if (confirmed)
                RenderSettings.resetAll(options);
            minecraft.gui.setScreen(
                confirmed ? new VideoSettingsScreen(lastScreen, minecraft, options) : this);
        }, title, Component.translatable("primept.settings.reset.confirm")));
    }
}
