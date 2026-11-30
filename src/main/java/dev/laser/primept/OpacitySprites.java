package dev.laser.primept;

import java.nio.ByteBuffer;
import net.minecraft.client.Minecraft;
import net.minecraft.client.renderer.texture.TextureAtlas;

/** 在资源代准备时读取游戏实际使用的 mip 0。每个纹素保留所有有效动画帧的裁切结果。 */
final class OpacitySprites {
    static void capture(Minecraft mc, TerrainPacket out) {
        var atlas = (TextureAtlas)mc.getTextureManager().getTexture(TextureAtlas.LOCATION_BLOCKS);
        for (var sprite : atlas.sprites) {
            var contents = sprite.contents();
            var image = contents.byMipLevel[0];
            int width = contents.width(), height = contents.height();
            int x0 = Math.round(sprite.getU0() * atlas.getTexture().getWidth(0));
            int y0 = Math.round(sprite.getV0() * atlas.getTexture().getHeight(0));
            out.integer(x0);
            out.integer(y0);
            out.integer(width);
            out.integer(height);
            int animation = contents.isAnimated() ? 1 : 0;
            byte[] states = new byte[Math.multiplyExact(width, height)];
            if (contents.transparency().isOpaque()) {
                out.integer(animation);
                java.util.Arrays.fill(states, (byte)2);
                out.append(ByteBuffer.wrap(states));
                continue;
            }
            // 静态 sprite 的主帧位于原图左上角。动画的索引以源图每行帧数展开。
            int minAlpha = 255, maxAlpha = 0;
            var frames = contents.getUniqueFrames();
            int columns = image.getWidth() / width;
            for (int i = 0; i < frames.size(); i++) {
                int frame = contents.isAnimated() ? frames.getInt(i) : 0;
                int x = (frame % columns) * width, y = (frame / columns) * height;
                for (int row = 0; row < height; row++)
                    for (int col = 0; col < width; col++) {
                        int alpha = image.getPixel(x + col, y + row) >>> 24;
                        minAlpha = Math.min(minAlpha, alpha);
                        maxAlpha = Math.max(maxAlpha, alpha);
                        states[row * width + col] |= (byte)(alpha >= 128 ? 2 : 1);
                    }
            }
            // 高位为跨帧包络；旧包高位全零，表示完整的 [0,255] 范围。
            out.integer(animation | (minAlpha << 8) | ((255 - maxAlpha) << 16));
            // 帧间线性插值落在两端 alpha 之间。端点跨阈值时继续由 any-hit 取当前帧。
            out.append(ByteBuffer.wrap(states));
        }
    }
}
