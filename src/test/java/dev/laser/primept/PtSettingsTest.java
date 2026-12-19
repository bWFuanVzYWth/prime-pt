package dev.laser.primept;

import static org.junit.jupiter.api.Assertions.*;

import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import java.io.IOException;
import java.io.InputStreamReader;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;

class PtSettingsTest {
    @TempDir Path directory;

    private PtSettings load(String preferences) throws IOException {
        return new PtSettings(
            Files.writeString(directory.resolve("prime-pt.properties"), preferences));
    }

    @Test
    void configUsesCommandTokensAndUnits() throws IOException {
        var s = load("""
            path_tracing=off
            ray_traced_visibility=on
            mode=offline
            dlss_rr=off
            dlss_mode=ultra_performance
            primary_split=on
            specular_chain=off
            seamless_glass=off
            exposure_ev=-1.25
            saturation_adjustment=-35
            mesh_budget=1
            """);
        assertFalse(s.pathTracing.get());
        assertTrue(s.rayTracedVisibility.get());
        assertFalse(s.offlineSnapshot.get());
        assertFalse(s.dlssRr.get());
        assertFalse(s.seamlessGlass.get());
        assertTrue(s.seamlessGlass.fallback());
        assertEquals(4, s.dlssMode.get().sdkValue);
        assertEquals(-1.25f, s.exposureEv());
        assertEquals("-1.25", PtSettings.numberToken(s.exposureSteps.get(), 20));
        assertEquals(-35, s.saturationAdjustment.get());
        assertEquals(1, s.meshRequestLimit());
        assertEquals(1, s.sampling(true));
        assertEquals(0, s.sampling(false));
    }

    @Test
    void ignoresPersistedPauseAndRejectsInvalidBudgets() throws IOException {
        var s = load("mesh_budget=0\nmesh_paused=on\n");
        assertFalse(s.meshPaused.get());
        assertEquals(8, s.meshRequestLimit());
        var dispatcher = PtCommands.create(s);
        for (String args : List.of("mesh_budget 0", "mesh_budget 65", "mesh_paused 0"))
            assertTrue(dispatcher.parse("pt " + args, null).getReader().canRead(), args);
    }

    @Test
    void bounceLimitsAreIndependentAndBounded() throws IOException {
        var defaults = load("");
        assertEquals(16, defaults.realtimeBounces.get());
        assertEquals(64, defaults.offlineBounces.get());
        var limits = load("realtime_bounces=1\noffline_bounces=256\n");
        assertEquals(1, limits.realtimeBounces.get());
        assertEquals(256, limits.offlineBounces.get());
        var invalid = load("realtime_bounces=0\noffline_bounces=257\n");
        assertEquals(16, invalid.realtimeBounces.get());
        assertEquals(64, invalid.offlineBounces.get());
        var dispatcher = PtCommands.create(limits);
        for (var key : List.of("realtime_bounces", "offline_bounces")) {
            for (int n : new int[] {0, 1, 16, 64, 256, 257}) {
                var result = dispatcher.parse("pt " + key + " " + n, null);
                assertEquals(n < 1 || n > 256, result.getReader().canRead());
            }
        }
        assertEquals(16, limits.realtimeBounces.fallback());
        assertEquals(64, limits.offlineBounces.fallback());
    }

    @Test
    void experimentalRendererIsPersistentButDoesNotStartASnapshot() throws IOException {
        assertFalse(load("").offlineVcm.get());
        assertFalse(load("offline_renderer=unknown").offlineVcm.get());
        var settings = load("offline_renderer=vcm\nmode=offline\n");
        assertTrue(settings.offlineVcm.get());
        assertFalse(settings.offline());
    }

    @Test
    void lightPathStepsUseCountsInCommandsAndStorage() throws IOException {
        for (int n = 8; n <= 23; n++) {
            int paths = 1 << n;
            assertEquals(paths, load("vcm_paths=" + paths + "\n").vcmPaths());
        }
        for (String invalid : List.of("0", "255", "257", "16777216", "abc"))
            assertEquals(1 << 23, load("vcm_paths=" + invalid + "\n").vcmPaths());
        assertEquals(1 << 23, load("").vcmPaths());
    }

    @Test
    void samplingBitsMatchVoxelPt() throws IOException {
        var defaults = load("");
        assertEquals(2, defaults.sampling(true));
        assertTrue(defaults.seamlessGlass.get());
        for (int bits = 0; bits < 4; ++bits) {
            var s = load("primary_split=" + ((bits & 1) != 0 ? "on" : "off") +
                         "\nspecular_chain=" + ((bits & 2) != 0 ? "on" : "off"));
            assertEquals(bits, s.sampling(true));
            assertEquals(bits & ~1, s.sampling(false));
        }
    }

    @Test
    void menuCommandsAndTranslationsAgree() throws IOException {
        var s = load("");
        var dispatcher = PtCommands.create(s);
        var root = dispatcher.getRoot().getChild("pt");
        for (var locale : List.of("en_us", "zh_cn")) {
            JsonObject translations;
            try (var input = new InputStreamReader(
                     getClass().getResourceAsStream("/assets/prime_pt/lang/" + locale + ".json"),
                     StandardCharsets.UTF_8)) {
                translations = JsonParser.parseReader(input).getAsJsonObject();
            }
            assertTrue(translations.has("primept.command.status"));
            int count = 0;
            for (var section : s.sections) {
                assertTrue(translations.has("primept.section." + section.name()));
                assertTrue(translations.has("primept.command.help." + section.name()));
                for (var row : section.rows()) {
                    assertTrue(row.size() == 1 || row.size() == 2);
                    for (var control : row) {
                        ++count;
                        var key = "primept.settings." + control.key();
                        assertTrue(translations.has(key), key);
                        assertTrue(translations.has(key + ".tooltip"), key);
                        var command = root.getChild(control.key());
                        assertNotNull(command, key);
                        assertNotNull(command.getCommand(), key);
                        for (var arg : command.getChildren()) {
                            if (arg instanceof com.mojang.brigadier.tree.LiteralCommandNode<?> &&
                                !control.key().equals("vcm_paths") &&
                                !List.of("on", "off").contains(arg.getName()))
                                assertTrue(translations.has("primept.value." + arg.getName()),
                                           arg.getName());
                        }
                    }
                }
            }
            assertEquals(23, count);
            assertEquals(count + 3, root.getChildren().size());
        }
        for (var args :
             List.of("vcm_paths 256", "vcm_paths 524288", "vcm_paths 8388608",
                     "offline_renderer pt", "offline_renderer vcm", "primary_split on",
                     "specular_chain off", "seamless_glass on", "seamless_glass off",
                     "dlss_rr auto", "dlss_mode quality", "exposure_ev -1.25", "mesh_budget 1",
                     "mesh_budget 64", "mesh_paused on", "mesh_paused off", "status")) {
            var result = dispatcher.parse("pt " + args, null);
            assertFalse(result.getReader().canRead(), args);
            assertNotNull(result.getContext().getCommand(), args);
        }
    }
}
