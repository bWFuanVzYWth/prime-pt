package dev.laser.primept;

import com.mojang.brigadier.CommandDispatcher;
import com.mojang.brigadier.arguments.FloatArgumentType;
import com.mojang.brigadier.arguments.IntegerArgumentType;
import com.mojang.brigadier.builder.LiteralArgumentBuilder;
import com.mojang.brigadier.builder.RequiredArgumentBuilder;
import com.mojang.brigadier.exceptions.CommandSyntaxException;
import java.util.List;
import java.util.function.Function;
import net.minecraft.client.Minecraft;
import net.minecraft.client.OptionInstance;
import net.minecraft.client.Options;
import net.minecraft.client.multiplayer.ClientSuggestionProvider;
import net.minecraft.network.chat.Component;
import net.minecraft.network.chat.ComponentUtils;

/** 每个连接拥有一个客户端命令树。查询与修改均使用菜单持有的 OptionInstance。 */
public final class PtCommands {
    private PtCommands() {
    }

    /** 创建本地命令及其原版 Brigadier 补全节点。 */
    public static CommandDispatcher<ClientSuggestionProvider> create(Options options) {
        var render = ((RenderSettings.Owner)options).primept$renderSettings();
        var displayOwner = (DisplaySettings.Owner)options;
        var display = displayOwner.primept$displaySettings();
        var solar = displayOwner.primept$solarSettings();
        var root = literal("pt").executes(context -> help());
        root.then(literal("help").executes(context -> help()));
        root.then(literal("reset").executes(context -> {
            RenderSettings.resetAll(options);
            message("primept.command.reset");
            return 1;
        }));
        toggle(root, "enabled", render.enabled, "on", "off");
        toggle(root, "mode", render.offline, "offline", "realtime");
        root.then(choices("denoiser", render.dlss, List.of(true, false),
                          enabled -> enabled ? "auto" : "off")
                      .then(literal("dlss").executes(
                          context -> set("denoiser", render.dlss, true, "auto"))));
        toggle(root, "rr", render.dlss, "on", "off");
        var quality = ClientSession.DLSS_QUALITY;
        root.then(choices("quality", quality, List.of(ClientSession.DlssQuality.values()),
                          ClientSession.DlssQuality::token));
        toggle(root, "vanilla_rt", render.vanillaRt, "on", "off");
        toggle(root, "mis", render.balanceMis, "balance", "power");
        toggle(root, "roulette", render.linearRoulette, "linear", "sqrt");
        toggle(root, "fresnel", render.linearFresnel, "linear", "sqrt");
        toggle(root, "primary_2spp", render.primarySplit, "on", "off");
        toggle(root, "specular_chain", render.specularChain, "on", "off");
        toggle(root, "omm", ClientSession.OMM, "auto", "off");
        root.then(choices("ser", ClientSession.SER, List.of(true, false),
                          enabled -> enabled ? "auto" : "off")
                      .then(literal("on").executes(
                          context -> set("ser", ClientSession.SER, true, "auto"))));
        number(root, "build_budget", ClientSession.BUILD_BUDGET);
        number(root, "latitude", solar.latitude);
        number(root, "solar_longitude", solar.longitude);
        toggle(root, "view_fog", display.viewFog, "on", "off");
        root.then(literal("exposure")
                      .executes(context -> value("exposure", Float.toString(display.exposureEv())))
                      .then(RequiredArgumentBuilder
                                .<ClientSuggestionProvider, Float>argument(
                                    "ev", FloatArgumentType.floatArg(-4, 4))
                                .executes(context -> {
                                    float ev = FloatArgumentType.getFloat(context, "ev");
                                    display.exposure.set(
                                        Math.round(ev * DisplaySettings.STEPS_PER_EV));
                                    return value("exposure", Float.toString(display.exposureEv()));
                                })));
        number(root, "hue", display.hue);
        number(root, "saturation", display.saturation);
        toggle(root, "bloom", display.bloom, "on", "off");

        var dispatcher = new CommandDispatcher<ClientSuggestionProvider>();
        dispatcher.register(root);
        return dispatcher;
    }

    /** 返回 true 时命令已由客户端处理，调用者应取消网络发送。 */
    public static boolean execute(CommandDispatcher<ClientSuggestionProvider> dispatcher,
                                  ClientSuggestionProvider source, String command) {
        String input = command.strip();
        if (!input.equals("pt") && !input.startsWith("pt "))
            return false;
        try {
            dispatcher.execute(input, source);
        } catch (CommandSyntaxException error) {
            message("primept.command.invalid", ComponentUtils.fromMessage(error.getRawMessage()));
        }
        return true;
    }

    private static LiteralArgumentBuilder<ClientSuggestionProvider> literal(String name) {
        return LiteralArgumentBuilder.literal(name);
    }

    private static <T> LiteralArgumentBuilder<ClientSuggestionProvider> choices(
        String name, OptionInstance<T> target, List<T> values, Function<T, String> token) {
        var entry = literal(name).executes(context -> value(name, token.apply(target.get())));
        for (T value : values) {
            String text = token.apply(value);
            entry.then(literal(text).executes(context -> set(name, target, value, text)));
        }
        return entry;
    }

    private static void toggle(LiteralArgumentBuilder<ClientSuggestionProvider> root, String name,
                               OptionInstance<Boolean> target, String on, String off) {
        root.then(choices(name, target, List.of(true, false), enabled -> enabled ? on : off));
    }

    private static void number(LiteralArgumentBuilder<ClientSuggestionProvider> root, String name,
                               OptionInstance<Integer> target) {
        var range = (OptionInstance.IntRange)target.values();
        var amount = RequiredArgumentBuilder.<ClientSuggestionProvider, Integer>argument(
            "value", IntegerArgumentType.integer(range.minInclusive(), range.maxInclusive()));
        root.then(literal(name)
                      .executes(context -> value(name, target.get().toString()))
                      .then(amount
                                .suggests((context, builder) -> {
                                    String current = target.get().toString();
                                    if (current.startsWith(builder.getRemaining()))
                                        builder.suggest(current);
                                    return builder.buildFuture();
                                })
                                .executes(context -> {
                                    int number = IntegerArgumentType.getInteger(context, "value");
                                    return set(name, target, number, Integer.toString(number));
                                })));
    }

    private static <T> int set(String name, OptionInstance<T> target, T value, String token) {
        target.set(value);
        return value(name, token);
    }

    private static int value(String name, String token) {
        message("primept.command.value", "/pt " + name + " " + token);
        return 1;
    }

    private static int help() {
        message("primept.command.help");
        message("primept.command.help.rendering");
        message("primept.command.help.sampling");
        message("primept.command.help.performance");
        message("primept.command.help.lighting");
        message("primept.command.help.display");
        return 1;
    }

    private static void message(String key, Object... args) {
        Minecraft.getInstance().gui.hud.getChat().addClientSystemMessage(
            Component.translatable(key, args));
    }
}
