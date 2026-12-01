package dev.laser.primept;

import net.minecraft.client.Minecraft;
import net.minecraft.client.renderer.texture.TextureAtlas;
import net.minecraft.resources.Identifier;

final class VanillaMaterials {
    static TextureAtlas atlas(Minecraft mc, Identifier location) {
        return (TextureAtlas)mc.getTextureManager().getTexture(location);
    }

    static void capture(Minecraft mc, LiveNative gpu) throws Throwable {
        var packet = new TerrainPacket(true);
        for (var location :
             new Identifier[] {TextureAtlas.LOCATION_BLOCKS, TextureAtlas.LOCATION_ITEMS}) {
            var atlas = atlas(mc, location);
            int w = atlas.getTexture().getWidth(0), h = atlas.getTexture().getHeight(0);
            packet.integer(w);
            packet.integer(h);
            int countAt = packet.size(), count = 0;
            packet.integer(0);
            for (var sprite : atlas.sprites) {
                var contents = sprite.contents();
                var id = contents.name();
                if (!id.getNamespace().equals("minecraft"))
                    continue;
                var image = id.withPath(path -> "textures/" + path + ".png");
                var resource = mc.getResourceManager().getResource(image);
                if (resource.isEmpty() || !resource.get().sourcePackId().equals("vanilla"))
                    continue;
                var metadata =
                    mc.getResourceManager().getResource(image.withPath(path -> path + ".mcmeta"));
                if (metadata.isPresent() && !metadata.get().sourcePackId().equals("vanilla"))
                    continue;
                packet.integer(Math.round(sprite.getU0() * w));
                packet.integer(Math.round(sprite.getV0() * h));
                packet.integer(contents.width());
                packet.integer(contents.height());
                packet.string(id.toString());
                count++;
            }
            packet.patch(countAt, count);
        }
        gpu.presets(packet.bytes());
    }
    static long ticks(Minecraft mc) {
        long block = ((AtlasClock)atlas(mc, TextureAtlas.LOCATION_BLOCKS)).primePtTicks();
        long item = ((AtlasClock)atlas(mc, TextureAtlas.LOCATION_ITEMS)).primePtTicks();
        return (block & 0xffffffffL) | (item << 32);
    }
}
