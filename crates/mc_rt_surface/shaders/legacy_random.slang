module legacy_random;

// Minecraft Mth.getSeed、LegacyRandomSource.next 和 BitRandomSource.nextInt/nextLong。
// 以低、高两个 uint 复现 Java long 的溢出；宿主 Vulkan 设备无需开启 shaderInt64。
public static const uint2 LCG_MULTIPLIER = uint2(0xdeece66d, 5);

struct Product {
    uint lo, hi;
};
func wide_mul(a : uint, b : uint) -> Product {
    return spirv_asm {
    result:
        $$Product = OpUMulExtended $a $b;
    };
}
func mul64(a : uint2, b : uint2) -> uint2 {
    let p = wide_mul(a.x, b.x);
    return uint2(p.lo, p.hi + a.x * b.y + a.y * b.x);
}
func add64(a : uint2, b : uint2) -> uint2 {
    let lo = a.x + b.x;
    return uint2(lo, a.y + b.y + uint(lo < a.x));
}
func signed64(x : int) -> uint2 {
    return uint2(asuint(x), asuint(x >> 31));
}
public func position_seed(p : int3) -> uint2 {
    var h = signed64(asint(asuint(p.x) * 3129871u)) ^ mul64(signed64(p.z), uint2(116129781, 0)) ^
            signed64(p.y);
    h = mul64(h, add64(mul64(h, uint2(42317861, 0)), uint2(11, 0)));
    return uint2((h.x >> 16) | (h.y << 16), h.y >> 16) ^ LCG_MULTIPLIER;
}
public func next_word(inout state : uint2) -> uint {
    state = add64(mul64(state, LCG_MULTIPLIER), uint2(11, 0));
    state.y &= 65535;
    return (state.x >> 16) | (state.y << 16);
}
public func next_bounded(inout state : uint2, bound : uint) -> uint {
    var bits = next_word(state) >> 1;
    if ((bound & (bound - 1)) == 0)
        return bits >> (31u - uint(firstbithigh(bound)));
    for (;;) {
        let r = bits % bound;
        if (bits - r + (bound - 1) <= 0x7fffffff)
            return r;
        bits = next_word(state) >> 1;
    }
}
