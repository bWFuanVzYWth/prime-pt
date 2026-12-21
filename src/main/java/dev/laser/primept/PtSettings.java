package dev.laser.primept;

import com.mojang.serialization.Codec;
import java.io.IOException;
import java.nio.file.*;
import java.util.List;
import java.util.Locale;
import java.util.Properties;
import java.util.function.Function;
import java.util.stream.Collectors;
import net.fabricmc.loader.api.FabricLoader;
import net.minecraft.client.OptionInstance;
import net.minecraft.client.Options;
import net.minecraft.client.gui.components.OptionsList;
import net.minecraft.network.chat.Component;

/** 每个 Minecraft Options 独占一份。菜单、命令和配置文件共享键、取值与默认值。 */
public final class PtSettings {
    // ClientInformation 的视距、服务端距离跟踪器的最远哨兵（视距 + 2）均用有符号 byte。
    public static final int MAX_RENDER_DISTANCE = 120;

    /** 由 Options mixin 提供，切换世界时保留用户偏好。 */
    public interface Owner {
        /** 取当前客户端的设置，不转移所有权。 */
        PtSettings primept$settings();
    }

    /** 取菜单和渲染会话共用的设置。 */
    public static PtSettings of(Options options) {
        return ((Owner)options).primept$settings();
    }

    private static final org.slf4j.Logger LOG = org.slf4j.LoggerFactory.getLogger("prime_pt");
    private final Path file;
    // 限于加载和设置变更。逐帧渲染只读下方的类型化字段。
    private final Properties saved = new Properties();
    private boolean resetting;

    record
        Control<T>(String key, OptionInstance<T> widget, T fallback, PtCommands.Binding command) {
        T get() {
            return widget.get();
        }
        void reset() {
            widget.set(fallback);
        }
    }
    record Section(String name, List<List<Control<?>>> rows) {}

    enum DlssMode {
        DLAA(0),
        QUALITY(1),
        BALANCED(2),
        PERFORMANCE(3),
        ULTRA_PERFORMANCE(4);

        final int sdkValue;
        DlssMode(int sdkValue) {
            this.sdkValue = sdkValue;
        }
        String token() {
            return name().toLowerCase(Locale.ROOT);
        }
    }

    final Control<Boolean> pathTracing, offlineSnapshot, offlineVcm, dlssRr, rayTracedVisibility;
    final Control<DlssMode> dlssMode;
    final Control<Boolean> primarySplit, specularChain;
    final Control<Integer> realtimeBounces, offlineBounces, vcmPathExponent;
    final Control<Boolean> omm, ser, meshPaused, viewFog, seamlessGlass, bloom;
    final Control<Integer> meshBudget, latitude, solarLongitude, exposureSteps, hueRecovery,
        saturationAdjustment;
    final List<Section> sections;
    final SolarClock solarClock = new SolarClock();
    boolean rrUnavailable;

    private static final int STEPS_PER_EV = 20;
    private static final String SNAPSHOT_MODE = "mode", MESH_PAUSED = "mesh_paused";

    /** 加载 Prime PT 偏好。快照模式、建网暂停和设备拒绝 RR 的状态不跨世界保存。 */
    public PtSettings() {
        this(FabricLoader.getInstance().getConfigDir().resolve("prime-pt.properties"));
    }

    PtSettings(Path file) {
        this.file = file;
        if (Files.isRegularFile(file)) {
            try (var input = Files.newBufferedReader(file)) {
                saved.load(input);
            } catch (IOException | IllegalArgumentException error) {
                saved.clear();
                LOG.warn("Cannot read Prime PT settings", error);
            }
        }
        pathTracing = toggle("path_tracing", true, this::selectionChanged);
        rayTracedVisibility = toggle("ray_traced_visibility", false, this::selectionChanged);
        offlineSnapshot =
            binary(SNAPSHOT_MODE, false, "offline", "realtime", this::selectionChanged);
        offlineVcm = binary("offline_renderer", false, "vcm", "pt", null);
        vcmPathExponent = lightPaths();
        dlssRr = binary("dlss_rr", true, "auto", "off", this::selectionChanged);
        dlssMode =
            choice("dlss_mode", DlssMode.PERFORMANCE, List.of(DlssMode.values()), DlssMode::token,
                   Codec.STRING.xmap(DlssMode::valueOf, DlssMode::name), null);

        primarySplit = toggle("primary_split", false, this::selectionChanged);
        specularChain = toggle("specular_chain", true, this::selectionChanged);
        realtimeBounces = number("realtime_bounces", 1, 256, 16, 1, Object::toString);
        offlineBounces = number("offline_bounces", 1, 256, 64, 1, Object::toString);

        omm = binary("omm", true, "auto", "off", ClientSession::reset);
        ser = binary("ser", true, "auto", "off", ClientSession::reset);
        meshPaused = toggle(MESH_PAUSED, false, null);
        meshBudget = number("mesh_budget", 1, 64, 8, 1, Object::toString);
        latitude = number("latitude", -90, 90, 30, 1, v -> v + "°");
        solarLongitude = number("solar_longitude", 0, 359, 0, 1, v -> v + "°");
        viewFog = toggle("view_fog", true, null);
        seamlessGlass = toggle("seamless_glass", true, null);
        exposureSteps =
            number("exposure_ev", -4, 4, 0, STEPS_PER_EV,
                   v -> String.format(Locale.ROOT, "%+.2f EV", (float)v / STEPS_PER_EV));
        hueRecovery = number("hue_recovery", 0, 100, 50, 1, v -> v + "%");
        saturationAdjustment =
            number("saturation_adjustment", -100, 100, 0, 1, v -> (v > 0 ? "+" : "") + v + "%");
        bloom = toggle("bloom", true, null);

        sections = List.of(
            new Section("rendering", List.of(List.of(pathTracing, rayTracedVisibility),
                                             List.of(offlineSnapshot, dlssRr), List.of(dlssMode),
                                             List.of(offlineVcm), List.of(vcmPathExponent))),
            new Section("sampling", List.of(List.of(primarySplit, specularChain),
                                            List.of(realtimeBounces), List.of(offlineBounces))),
            new Section("performance",
                        List.of(List.of(omm, ser), List.of(meshBudget), List.of(meshPaused))),
            new Section("lighting", List.of(List.of(latitude, solarLongitude),
                                            List.of(viewFog, seamlessGlass))),
            new Section("display",
                        List.of(List.of(exposureSteps), List.of(hueRecovery, saturationAdjustment),
                                List.of(bloom))));
    }

    /** 按命令帮助中的分组添加菜单。单项占满一行，避免长标签截断。 */
    public void addOptions(OptionsList list) {
        for (var section : sections) {
            list.addHeader(Component.translatable("primept.section." + section.name()));
            for (var row : section.rows()) {
                if (row.size() == 1)
                    list.addBig(row.getFirst().widget());
                else
                    list.addSmall(row.getFirst().widget(), row.getLast().widget());
            }
        }
    }

    /** 恢复全部默认值，通过原有回调更新设备和会话。 */
    public void resetAll() {
        resetting = true;
        try {
            for (var section : sections)
                for (var row : section.rows())
                    for (var control : row)
                        control.reset();
        } finally {
            resetting = false;
        }
        saved.clear();
        save();
    }

    // 对应 voxel_pt::SamplingStrategies 的宿主位掩码。
    static final int PRIMARY_SPLIT = 1;
    private static final int SPECULAR_CHAIN = 2;

    int sampling(boolean realtime) {
        return (realtime && primarySplit.get() ? PRIMARY_SPLIT : 0) |
            (specularChain.get() ? SPECULAR_CHAIN : 0);
    }

    /** 仅 PT 快照排除交互提示。关闭 PT 后离线偏好不影响光追可见性。 */
    public boolean offline() {
        return pathTracing.get() && offlineSnapshot.get();
    }

    // 暂停只阻止新请求，已提交的任务仍由正常帧接收。
    int meshRequestLimit() {
        return meshPaused.get() ? 0 : meshBudget.get();
    }

    float exposureEv() {
        return (float)exposureSteps.get() / STEPS_PER_EV;
    }

    private void selectionChanged() {
        if (!pathTracing.get() || !dlssRr.get())
            rrUnavailable = false;
        ClientSession.selectionChanged(this);
    }

    private static Component tooltip(String key, String arguments) {
        return Component.translatable("primept.settings." + key + ".tooltip")
            .append("\n/pt " + key + " " + arguments);
    }

    private Control<Boolean> toggle(String key, boolean fallback, Runnable changed) {
        return binary(key, fallback, "on", "off", changed);
    }

    private Control<Boolean> binary(String key, boolean fallback, String yes, String no,
                                    Runnable changed) {
        return choice(key, fallback, List.of(true, false), v -> v ? yes : no, Codec.BOOL, changed);
    }

    private static Component label(String token) {
        return Component.translatable(
            (token.equals("on") || token.equals("off") ? "options." : "primept.value.") + token);
    }

    private <T> Control<T> choice(String key, T fallback, List<T> values, Function<T, String> token,
                                  Codec<T> codec, Runnable changed) {
        boolean persistent = !key.equals(SNAPSHOT_MODE) && !key.equals(MESH_PAUSED);
        if (!persistent)
            saved.remove(key);
        String stored = saved.getProperty(key);
        T initial = fallback;
        if (stored != null) {
            var match = values.stream().filter(v -> token.apply(v).equals(stored)).findFirst();
            if (match.isEmpty())
                LOG.warn("Invalid {} value: {}", key, stored);
            initial = match.orElse(fallback);
        }
        String syntax = values.stream().map(token).collect(Collectors.joining("|"));
        var option = new OptionInstance<T>(
            "primept.settings." + key, OptionInstance.cachedConstantTooltip(tooltip(key, syntax)),
            (caption, value)
                -> label(token.apply(value)),
            new OptionInstance.Enum<>(values, codec), initial, value -> {
                if (persistent) {
                    saved.setProperty(key, token.apply(value));
                    save();
                }
                if (changed != null)
                    changed.run();
            });
        return new Control<>(key, option, fallback,
                             () -> PtCommands.choices(key, option, values, token));
    }

    // 仅滑条在内部使用整数档。配置和命令始终使用面向用户的单位。
    int vcmPaths() {
        return 1 << vcmPathExponent.get();
    }

    private Control<Integer> lightPaths() {
        String key = "vcm_paths";
        int min = 8, max = 23;
        var levels = java.util.stream.IntStream.rangeClosed(min, max).boxed().toList();
        Function<Integer, String> token = n -> Integer.toString(1 << n);
        String stored = saved.getProperty(key, token.apply(max));
        int initial =
            levels.stream().filter(n -> token.apply(n).equals(stored)).findFirst().orElse(max);
        if (!token.apply(initial).equals(stored)) {
            saved.remove(key);
            LOG.warn("Invalid {} value: {}", key, stored);
        }
        var option = new OptionInstance<Integer>(
            "primept.settings." + key, OptionInstance.cachedConstantTooltip(tooltip(key, "524288")),
            (caption, n)
                -> Component.translatable("options.generic_value", caption,
                                          String.format(Locale.ROOT, "%,d (2^%d)", 1 << n, n)),
            new OptionInstance.IntRange(min, max, false), initial, n -> {
                saved.setProperty(key, token.apply(n));
                save();
            });
        return new Control<>(key, option, max,
                             () -> PtCommands.choices(key, option, levels, token));
    }

    private Control<Integer> number(String key, int min, int max, int fallback, int scale,
                                    Function<Integer, String> format) {
        int initial = fallback * scale;
        var stored = saved.getProperty(key);
        if (stored != null) {
            try {
                float value = scale == 1 ? Integer.parseInt(stored) : Float.parseFloat(stored);
                if (!(min <= value && value <= max))
                    throw new NumberFormatException();
                initial = Math.round(value * scale);
            } catch (NumberFormatException error) {
                saved.remove(key);
                LOG.warn("Invalid {} value: {}", key, stored);
            }
        }
        var option = new OptionInstance<Integer>(
            "primept.settings." + key,
            OptionInstance.cachedConstantTooltip(tooltip(key, min + ".." + max)),
            (caption, v)
                -> Component.translatable("options.generic_value", caption, format.apply(v)),
            new OptionInstance.IntRange(min * scale, max * scale), initial, v -> {
                saved.setProperty(key, numberToken(v, scale));
                save();
            });
        return new Control<>(key, option, fallback * scale,
                             () -> PtCommands.number(key, option, min, max, scale));
    }

    static String numberToken(int steps, int scale) {
        return scale == 1 ? Integer.toString(steps) : Float.toString((float)steps / scale);
    }

    private void save() {
        if (resetting)
            return;
        try (var output = Files.newBufferedWriter(file)) {
            saved.store(output, "Prime PT");
        } catch (IOException error) {
            LOG.warn("Cannot save Prime PT settings", error);
        }
    }
}
