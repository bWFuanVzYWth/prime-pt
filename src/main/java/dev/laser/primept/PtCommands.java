package dev.laser.primept;

import com.mojang.brigadier.CommandDispatcher;
import com.mojang.brigadier.arguments.FloatArgumentType;
import com.mojang.brigadier.arguments.IntegerArgumentType;
import com.mojang.brigadier.builder.LiteralArgumentBuilder;
import com.mojang.brigadier.builder.RequiredArgumentBuilder;
import com.mojang.brigadier.exceptions.CommandSyntaxException;
import java.util.List;
import java.util.StringJoiner;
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

    interface Binding {
        LiteralArgumentBuilder<ClientSuggestionProvider> create();
    }

    /** 从设置定义创建每个连接独有的命令树。重新连接时不沿用上一次的 Brigadier 节点。 */
    public static CommandDispatcher<ClientSuggestionProvider> create(Options options) {
        return create(PtSettings.of(options));
    }

    static CommandDispatcher<ClientSuggestionProvider> create(PtSettings settings) {
        var root = literal("pt").executes(context -> help(settings));
        root.then(literal("help").executes(context -> help(settings)));
        root.then(literal("status").executes(context -> {
            message("primept.command.status", ClientSession.status(settings));
            return 1;
        }));
        root.then(literal("reset").executes(context -> {
            settings.resetAll();
            message("primept.command.reset");
            return 1;
        }));
        for (var section : settings.sections)
            for (var row : section.rows())
                for (var control : row)
                    root.then(control.command().create());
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

    static <T> LiteralArgumentBuilder<ClientSuggestionProvider> choices(String name,
                                                                        OptionInstance<T> target,
                                                                        List<T> values,
                                                                        Function<T, String> token) {
        var entry = literal(name).executes(context -> value(name, token.apply(target.get())));
        for (T value : values) {
            String text = token.apply(value);
            entry.then(literal(text).executes(context -> set(name, target, value, text)));
        }
        return entry;
    }

    static LiteralArgumentBuilder<ClientSuggestionProvider> number(String name,
                                                                   OptionInstance<Integer> target,
                                                                   int min, int max, int scale) {
        var entry = literal(name).executes(
            context -> value(name, PtSettings.numberToken(target.get(), scale)));
        if (scale != 1)
            return entry.then(
                RequiredArgumentBuilder
                    .<ClientSuggestionProvider, Float>argument("value",
                                                               FloatArgumentType.floatArg(min, max))
                    .executes(context -> {
                        var steps =
                            Math.round(FloatArgumentType.getFloat(context, "value") * scale);
                        return set(name, target, steps, PtSettings.numberToken(steps, scale));
                    }));
        return entry.then(RequiredArgumentBuilder
                              .<ClientSuggestionProvider, Integer>argument(
                                  "value", IntegerArgumentType.integer(min, max))
                              .suggests((context, builder) -> {
                                  String current = target.get().toString();
                                  if (current.startsWith(builder.getRemaining()))
                                      builder.suggest(current);
                                  return builder.buildFuture();
                              })
                              .executes(context -> {
                                  int n = IntegerArgumentType.getInteger(context, "value");
                                  return set(name, target, n, Integer.toString(n));
                              }));
    }

    private static <T> int set(String name, OptionInstance<T> target, T value, String token) {
        target.set(value);
        return value(name, token);
    }

    private static int value(String name, String token) {
        message("primept.command.value", "/pt " + name + " " + token);
        return 1;
    }

    private static int help(PtSettings settings) {
        message("primept.command.help");
        for (var section : settings.sections) {
            var keys = new StringJoiner(", ");
            for (var row : section.rows())
                for (var control : row)
                    keys.add(control.key());
            message("primept.command.help." + section.name(), keys.toString());
        }
        return 1;
    }

    private static void message(String key, Object... args) {
        Minecraft.getInstance().gui.hud.getChat().addClientSystemMessage(
            Component.translatable(key, args));
    }
}
