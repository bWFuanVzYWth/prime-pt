package dev.laser.primept;

import java.nio.ByteBuffer;

// 可复用的小端堆缓冲，只在捕获数据超过容量时扩容。
final class TerrainPacket {
    private static ByteBuffer buffer(int capacity) {
        return ByteBuffer.allocate(capacity).order(java.nio.ByteOrder.LITTLE_ENDIAN);
    }
    private ByteBuffer data = buffer(4096);
    void append(ByteBuffer bytes) {
        reserve(bytes.remaining());
        data.put(bytes);
    }
    void clear() {
        data.clear();
    }
    ByteBuffer bytes() {
        return data.duplicate().flip();
    }
    int size() {
        return data.position();
    }
    void reserve(int n) {
        if (data.remaining() >= n)
            return;
        var next = buffer(
            Math.max(Math.addExact(data.position(), n), Math.multiplyExact(2, data.capacity())));
        next.put(data.flip());
        data = next;
    }
    void string(String value) {
        var bytes = value.getBytes(java.nio.charset.StandardCharsets.UTF_8);
        integer(bytes.length);
        reserve(bytes.length);
        data.put(bytes);
    }
    void integer(int v) {
        reserve(4);
        data.putInt(v);
    }
    void scalar(float v) {
        reserve(4);
        data.putFloat(v);
    }
    void patch(int at, int v) {
        data.putInt(at, v);
    }
}
