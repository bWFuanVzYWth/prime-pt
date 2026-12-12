package dev.laser.primept;

import com.mojang.serialization.Codec;
import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;
import java.util.Properties;
import net.fabricmc.loader.api.FabricLoader;
import net.minecraft.client.OptionInstance;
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

    public final OptionInstance<Boolean> enabled, offline, dlss, vanillaRt;
    public final OptionInstance<Boolean> balanceMis, linearRoulette, linearFresnel, primarySplit;
    public final OptionInstance<Boolean> specularChain;

    /** 读取独立选项，首次启动时从旧渲染器选项迁移。 */
    public RenderSettings() {
        var saved = load();
        enabled = option("enabled", "options.on", "options.off", saved);
        offline = choice("mode", "primept.value.offline", "primept.value.realtime", false,
                         () -> ClientSession.selectionChanged(this));
        dlss = option("dlss", "primept.value.dlss", "options.off", saved);
        vanillaRt = option("vanilla_rt", "options.on", "options.off", saved);
        balanceMis = option("balance_mis", "primept.value.balance", "primept.value.power", saved);
        linearRoulette =
            option("linear_roulette", "primept.value.linear", "primept.value.sqrt", saved);
        linearFresnel =
            option("linear_fresnel", "primept.value.linear", "primept.value.sqrt", saved);
        primarySplit = option("primary_2spp", "options.on", "options.off", saved);
        specularChain = option("specular_chain", "options.on", "options.off", saved);
    }

    /** 前三位和第五位为采样特化，第四位只在实时模式启用首面双 pass。 */
    int sampling(boolean realtime) {
        return (balanceMis.get() ? 1 : 0) | (linearRoulette.get() ? 2 : 0) |
            (linearFresnel.get() ? 4 : 0) | (realtime && primarySplit.get() ? 8 : 0) |
            (specularChain.get() ? 16 : 0);
    }

    private OptionInstance<Boolean> option(String key, String yes, String no, Properties saved) {
        return choice(key, yes, no, Boolean.parseBoolean(saved.getProperty(key)), this::save);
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
                    switch (Files.readString(old).trim()) {
                    case "REALTIME_RR" -> {
                        saved.setProperty("enabled", "true");
                        saved.setProperty("dlss", "true");
                    }
                    case "true", "REALTIME_PT", "OFFLINE", "RESTIR_ENHANCED",
                        "RESTIR_CONDITIONAL", "RESTIR_CONDITIONAL_PAIRED" ->
                        saved.setProperty("enabled", "true");
                    case "VANILLA_RT" -> saved.setProperty("vanilla_rt", "true");
                    default -> {
                    }
                    }
                }
            }
        } catch (IOException | IllegalArgumentException error) {
            LOG.warn("Cannot read renderer settings", error);
        }
        return saved;
    }

    private void save() {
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
