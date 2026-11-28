package dev.laser.primept;

import com.mojang.renderpearl.api.textures.GpuTexture;
import net.minecraft.client.Minecraft;
import net.minecraft.client.renderer.texture.TextureAtlas;
import net.minecraft.core.BlockPos;
import net.minecraft.core.SectionPos;
import net.minecraft.world.level.chunk.status.ChunkStatus;

final class TerrainBatch {
    private SectionSnapshot snapshot;
    private GpuTexture texture;

    private final TerrainPacket sections = new TerrainPacket();
    private final TerrainPacket update = new TerrainPacket();

    void update(Minecraft mc, LiveNative gpu, BlockPos player) throws Throwable {
        var nextTexture =
            mc.getTextureManager().getTexture(TextureAtlas.LOCATION_BLOCKS).getTexture();
        int radius = mc.options.biomeBlendRadius().get();
        boolean reload = snapshot == null ||
                         snapshot.models != mc.getModelManager().getBlockStateModelSet() ||
                         texture != nextTexture;
        boolean leaves = mc.options.cutoutLeaves().get();
        var origin = gpu.origin;
        long changes = gpu.plan(player, (radius << 1) | (leaves ? 1 : 0), reload, origin);
        if (changes == 0)
            return;
        int x = origin.getInt(0), y = origin.getInt(4), z = origin.getInt(8);
        update.clear();
        sections.clear();
        if (reload) {
            snapshot = new SectionSnapshot(mc);
            texture = nextTexture;
            update.integer(texture.getWidth(0));
            update.integer(texture.getHeight(0));
        } else
            update.integer(0);
        snapshot.newStates.clear();
        snapshot.newParts.clear();
        snapshot.newFaces.clear();
        while (changes != 0) {
            int slot = Long.numberOfTrailingZeros(changes);
            changes &= changes - 1;
            int px = x + (slot & 3), pz = z + (slot >> 2 & 3), py = y + (slot >> 4);
            var level = mc.level;
            var chunk = level.getChunkSource().getChunk(px, pz, ChunkStatus.FULL, false);
            sections.integer(slot);
            if (chunk == null || py < level.getMinSectionY() || py > level.getMaxSectionY()) {
                sections.integer(0);
                continue;
            }
            var section = chunk.getSection(level.getSectionIndexFromSectionY(py));
            sections.integer(section.hasOnlyAir() ? 0 : 1);
            if (!section.hasOnlyAir())
                snapshot.capture(mc, section, SectionPos.of(px, py, pz), sections);
        }
        update.integer(snapshot.newStates.size());
        update.append(snapshot.newStates.bytes());
        update.integer(snapshot.newParts.size());
        update.append(snapshot.newParts.bytes());
        update.integer(snapshot.newFaces.size());
        update.append(snapshot.newFaces.bytes());
        update.append(sections.bytes());
        gpu.sections(update.bytes());
    }
}
