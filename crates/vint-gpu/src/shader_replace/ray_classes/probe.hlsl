// A single raw-bit class operation in the form used by the ray shaders.
// No ray or title resources. Each thread tests four 32-bit words.
ByteAddressBuffer src : register(t0, space1);
RWByteAddressBuffer dst : register(u1, space1);

uint4 classify(uint _1)
{
    uint _2 = (_1 >> 23u) & 255u;
    bool _3 = _2 == 255u;
    bool _4 = (_1 & 8388607u) == 0u;
    uint _5 = _3 ? 9u : ((_2 == 0u) ? (_4 ? 6u : 7u) : 8u);
    uint _6 = ((!_4) && _3) ? uint((_1 & 4194304u) != 0u) : (((_1 >> 31u) != 0u) ? (11u - _5) : _5);
    bool nan = ((3u >> _6) & 1u) != 0u;
    bool inf = ((516u >> _6) & 1u) != 0u;
#ifdef NEGATIVE_CONTROL
    // Deliberately wrong: discard signaling payloads and compare without
    // clearing the sign. Ensure each failure is observable on the GPU.
    nan = _1 > 0x7fbfffffu;
    inf = _1 == 0x7f800000u;
#endif
    return uint4(_1, uint(nan), uint(inf), nan ? 1u : (inf ? 2u : 0u));
}

[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    uint4 bits = src.Load4(id.x * 16u);
    dst.Store4(id.x * 64u, classify(bits.x));
    dst.Store4(id.x * 64u + 16u, classify(bits.y));
    dst.Store4(id.x * 64u + 32u, classify(bits.z));
    dst.Store4(id.x * 64u + 48u, classify(bits.w));
}
