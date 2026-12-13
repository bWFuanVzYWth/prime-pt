package dev.laser.primept;

import com.mojang.serialization.Codec;
import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;
import java.util.Properties;
import net.fabricmc.loader.api.FabricLoader;
import net.minecraft.client.OptionInstance;
import net.minecraft.client.Options;
import net.minecraft.network.chat.Component;

/** 由 Minecraft Options 持有。快照模式只在当前世界会话中生效。 */
public final class RenderSettings {
    /** 返回与游戏 Options 同寿命的设置。 */
    public interface Owner {
        RenderSettings primept$renderSettings();
    }

    private static final org.slf4j.Logger LOG = org.slf4j.LoggerFactory.getLogger("prime_pt");
    private static final Path DIRECTORY = FabricLoader.getInstance().getConfigDir();
    private static final Path CONFIG = DIRECTORY.resolve("prime-pt-render.properties");

    private static final boolean DEFAULT_PT = true;
    private static final boolean DEFAULT_RR = true;
    private static final boolean DEFAULT_CHAIN = true;

    // 当前世界的设备或 SDK 拒绝 RR 后继续普通 PT。切换世界或重新开启时再尝试，不写入偏好。
    boolean rrUnavailable;

    public final OptionInstance<Boolean> enabled, offline, dlss, vanillaRt;
    public final OptionInstance<Boolean> balanceMis, linearRoulette, linearFresnel, primarySplit;
    public final OptionInstance<Boolean> specularChain;

    /** 读取独立选项，首次启动时从旧渲染器选项迁移。 */
    public RenderSettings() {
        var saved = load();
        enabled = option("enabled", "options.on", "options.off", saved, DEFAULT_PT);
        offline = choice("mode", "primept.value.offline", "primept.value.realtime", false,
                         () -> ClientSession.selectionChanged(this));
        dlss = option("dlss", "primept.value.dlss", "options.off", saved, DEFAULT_RR);
        vanillaRt = option("vanilla_rt", "options.on", "options.off", saved, false);
        balanceMis =
            option("balance_mis", "primept.value.balance", "primept.value.power", saved, false);
        linearRoulette =
            option("linear_roulette", "primept.value.linear", "primept.value.sqrt", saved, false);
        linearFresnel =
            option("linear_fresnel", "primept.value.linear", "primept.value.sqrt", saved, false);
        primarySplit = option("primary_2spp", "options.on", "options.off", saved, false);
        specularChain = option("specular_chain", "options.on", "options.off", saved, DEFAULT_CHAIN);
    }

    /** 只恢复 Prime PT 选项。通过原有回调保存配置并应用渲染设置。 */
    public static void resetAll(Options options) {
        var render = ((Owner)options).primept$renderSettings();
        var owner = (DisplaySettings.Owner)options;
        var display = owner.primept$displaySettings();
        var solar = owner.primept$solarSettings();
        render.vanillaRt.set(false);
        render.enabled.set(DEFAULT_PT);
        render.offline.set(false);
        render.dlss.set(DEFAULT_RR);
        render.balanceMis.set(false);
        render.linearRoulette.set(false);
        render.linearFresnel.set(false);
        render.primarySplit.set(false);
        render.specularChain.set(DEFAULT_CHAIN);
        ClientSession.DLSS_QUALITY.set(ClientSession.DlssQuality.PERFORMANCE);
        ClientSession.OMM.set(true);
        ClientSession.SER.set(true);
        ClientSession.BUILD_BUDGET.set(8);
        solar.latitude.set(30);
        solar.longitude.set(0);
        display.viewFog.set(true);
        display.exposure.set(0);
        display.hue.set(50);
        display.saturation.set(0);
        display.bloom.set(true);
    }

    static final int PRIMARY_SPLIT = 8;

    /** 前三位和第五位为采样特化，第四位只在实时模式启用首面双 pass。 */
    int sampling(boolean realtime) {
        return (balanceMis.get() ? 1 : 0) | (linearRoulette.get() ? 2 : 0) |
            (linearFresnel.get() ? 4 : 0) | (realtime && primarySplit.get() ? PRIMARY_SPLIT : 0) |
            (specularChain.get() ? 16 : 0);
    }

    private OptionInstance<Boolean> option(String key, String yes, String no, Properties saved,
                                           boolean fallback) {
        String value = saved.getProperty(key);
        return choice(key, yes, no, value == null ? fallback : Boolean.parseBoolean(value),
                      this::save);
    }

    private static OptionInstance<Boolean> choice(String key, String yes, String no,
                                                  boolean initial, Runnable changed) {
        String title = "primept.settings." + key;
        return new OptionInstance<>(
            title, OptionInstance.cachedConstantTooltip(Component.translatable(title + ".tooltip")),
            (caption, value)
                -> Component.translatable(value ? yes : no),
            new OptionInstance.Enum<>(List.of(false, true), Codec.BOOL), initial,
            value -> changed.run());
    }

    private static Properties load() {
        var saved = new Properties();
        try {
            if (Files.isRegularFile(CONFIG)) {
                try (var input = Files.newBufferedReader(CONFIG)) {
                    saved.load(input);
                }
            } else {
                var old = DIRECTORY.resolve("prime-pt-first-hit.txt");
                if (Files.isRegularFile(old)) {
                    // 旧的单项渲染器选择同时决定 PT 和 RR，避免新默认值覆盖禁用或原版光追。
                    String mode = Files.readString(old).trim();
                    switch (mode) {
                    case "false", "OFF" -> saved.setProperty("enabled", "false");
                    case "VANILLA_RT" -> {
                        saved.setProperty("enabled", "false");
                        saved.setProperty("vanilla_rt", "true");
                    }
                    case "true", "REALTIME_PT", "OFFLINE", "RESTIR_ENHANCED",
                        "RESTIR_CONDITIONAL", "RESTIR_CONDITIONAL_PAIRED" ->
                        saved.setProperty("dlss", "false");
                    }
                }
            }
        } catch (IOException | IllegalArgumentException error) {
            LOG.warn("Cannot read renderer settings", error);
        }
        return saved;
    }

    private void save() {
        if (!enabled.get() || !dlss.get())
            rrUnavailable = false;
        var saved = new Properties();
        saved.setProperty("enabled", enabled.get().toString());
        saved.setProperty("dlss", dlss.get().toString());
        saved.setProperty("vanilla_rt", vanillaRt.get().toString());
        saved.setProperty("balance_mis", balanceMis.get().toString());
        saved.setProperty("linear_roulette", linearRoulette.get().toString());
        saved.setProperty("linear_fresnel", linearFresnel.get().toString());
        saved.setProperty("primary_2spp", primarySplit.get().toString());
        saved.setProperty("specular_chain", specularChain.get().toString());
        try (var output = Files.newBufferedWriter(CONFIG)) {
            saved.store(output, "Prime PT");
        } catch (IOException error) {
            LOG.warn("Cannot save renderer settings", error);
        }
        ClientSession.selectionChanged(this);
    }
}
