package dev.laser.primept;

import java.nio.ByteBuffer;

// 可复用的小端堆缓冲，只在捕获数据超过容量时扩容。
final class TerrainPacket {
    private ByteBuffer buffer(int capacity) {
        return (direct ? ByteBuffer.allocateDirect(capacity) : ByteBuffer.allocate(capacity))
            .order(java.nio.ByteOrder.LITTLE_ENDIAN);
    }
    private final boolean direct;
    private ByteBuffer data;
    TerrainPacket() {
        this(false);
    }
    TerrainPacket(boolean direct) {
        this.direct = direct;
        data = buffer(4096);
    }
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
    void words(int[] words) {
        int bytes = Math.multiplyExact(words.length, Integer.BYTES);
        reserve(bytes);
        data.asIntBuffer().put(words);
        data.position(data.position() + bytes);
    }
    void longs(long[] values) {
        int bytes = Math.multiplyExact(values.length, Long.BYTES);
        reserve(bytes);
        data.asLongBuffer().put(values);
        data.position(data.position() + bytes);
    }
    void longWord(long bits) {
        reserve(Long.BYTES);
        data.putLong(bits);
    }
    void coordinate(double v) {
        reserve(8);
        data.putDouble(v);
    }
    void scalar(float v) {
        reserve(4);
        data.putFloat(v);
    }
    // 只用于顺序追加的资源目录。索引在 clear 或改写已接收记录前释放。
    // 前两字为记录类型与槽号，后续字节完整相同的记录共用首次分配的槽。
    int internRecord(int start, java.util.Map<ByteBuffer, Integer> index) {
        var payload = data.slice(start + 8, size() - start - 8).asReadOnlyBuffer();
        int slot = index.size();
        var existing = index.putIfAbsent(payload, slot);
        if (existing == null)
            return slot;
        data.position(start);
        return existing;
    }
    void patch(int at, int v) {
        data.putInt(at, v);
    }
}
