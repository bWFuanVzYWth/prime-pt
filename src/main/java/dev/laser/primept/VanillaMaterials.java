package dev.laser.primept;

import net.minecraft.client.Minecraft;
import net.minecraft.client.renderer.texture.TextureAtlas;
import net.minecraft.resources.Identifier;

final class VanillaMaterials {
    static TextureAtlas atlas(Minecraft mc, Identifier location) {
        return (TextureAtlas)mc.getTextureManager().getTexture(location);
    }

    static void capture(Minecraft mc, LiveNative gpu) throws Throwable {
        gpu.presets(capture(mc, true).bytes());
    }
    static TerrainPacket capture(Minecraft mc, boolean direct) {
        var packet = new TerrainPacket(direct);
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
                if (resource.isEmpty())
                    continue;
                var metadata =
                    mc.getResourceManager().getResource(image.withPath(path -> path + ".mcmeta"));
                boolean vanilla =
                    resource.get().sourcePackId().equals("vanilla") &&
                    (metadata.isEmpty() || metadata.get().sourcePackId().equals("vanilla"));
                // 资源包覆盖的方块仍发布 sprite 位置，供原生端识别介质；MERS 只匹配原版。
                if (!vanilla && !location.equals(TextureAtlas.LOCATION_BLOCKS))
                    continue;
                packet.integer(Math.round(sprite.getU0() * w));
                packet.integer(Math.round(sprite.getV0() * h));
                packet.integer(contents.width());
                packet.integer(contents.height());
                packet.string(vanilla ? id.toString() : id + "#optical");
                count++;
            }
            packet.patch(countAt, count);
        }
        return packet;
    }
    static long ticks(Minecraft mc) {
        long block = ((AtlasClock)atlas(mc, TextureAtlas.LOCATION_BLOCKS)).primePtTicks();
        long item = ((AtlasClock)atlas(mc, TextureAtlas.LOCATION_ITEMS)).primePtTicks();
        return (block & 0xffffffffL) | (item << 32);
    }
}
