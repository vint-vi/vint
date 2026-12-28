// SPDX-License-Identifier: GPL-3.0-or-later
// Basis of a tiled material light (48e74d16cbfa45e3, 21e71a8255a23fba,
// e3bcc5316b65b7b0). Vodka Continued's transmission light_one identifies
// the same packed axes. The pixel programs use separate products and sums,
// including the zero rule on the normalized components and cross products.
// The shadow and transmission programs use different arithmetic.
//
// The host validates the source range and binds the actual staged raw view
// of table A[27], resolving the inline heap/bias encoding before dispatch.
// Each input record spans 512 bytes. Three uint4 rows of output contain
// (B.xyz, half0), (A.xyz, half1), (C.xyz, raw flags) as dwords.
cbuffer Decode : register(b0) {
    uint sourceSlot;
    uint sourceBias;
    uint recordCount;
    uint outputOffset;
}
RWByteAddressBuffer decoded : register(u0);

uint read_word(ByteAddressBuffer source, uint address)
{
    uint sum = address + sourceBias;
    return source.Load(min(sum < sourceBias ? address : sum, 0x7fffffc0u));
}

float3 product(float3 x, float3 y)
{
    precise float3 p = x * y;
    return select(or(x == 0.0f, y == 0.0f), (float3)0.0f, p);
}

float3 axis(uint xy, uint z)
{
    float3 v = f16tof32(uint3(xy & 65535u, xy >> 16u, z & 65535u));
    precise float3 sq = v * v;
    precise float len2 = sq.z + (sq.y + sq.x);
    precise float scale = rsqrt(len2);
    return product(v, scale.xxx);
}

[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    if (id.x >= recordCount)
        return;
    ByteAddressBuffer source = ResourceDescriptorHeap[sourceSlot];
    uint base = id.x << 9u;
    uint flags = read_word(source, base + 24u);
    uint pair = read_word(source, base + 44u);
    precise float3 b = axis(read_word(source, base + 20u), flags);
    precise float3 a = axis(read_word(source, base + 32u), read_word(source, base + 36u));
    precise float3 c = product(a.zxy, b.yzx) - product(a.yzx, b.zxy);
    uint at = outputOffset + 48u * id.x;
    decoded.Store4(at,        asuint(float4(b, f16tof32(pair & 65535u))));
    decoded.Store4(at + 16u,  asuint(float4(a, f16tof32(pair >> 16u))));
    decoded.Store4(at + 32u,  uint4(asuint(c), flags));
}

// Offscreen scalar control only. Map a group to a single light, like the
// original wave traversal, and retain its active-lane broadcasts. Use the
// original per-dword offsets even when shift addition carries or saturates.
uint control_word(ByteAddressBuffer source, uint index, uint word)
{
    uint address = 512u * index + 4u * word;
    uint biased = address + sourceBias;
    if (biased >= sourceBias)
        address = biased;
    return source.Load(min(2147483584u, address));
}

float control_mul(float x, float y)
{
    precise float p = x * y;
    return x == 0.0f || y == 0.0f ? 0.0f : p;
}

float broadcast(float x)
{
    return asfloat(WaveReadLaneFirst(asuint(x)));
}

[numthreads(32, 1, 1)]
void reference(uint3 group : SV_GroupID, uint lane : SV_GroupIndex)
{
    if (group.x >= recordCount)
        return;
    ByteAddressBuffer source = ResourceDescriptorHeap[sourceSlot];
    uint u = control_word(source, group.x, 5u);
    uint v = control_word(source, group.x, 6u);
    uint w = control_word(source, group.x, 8u);
    uint r = control_word(source, group.x, 9u);
    uint s = control_word(source, group.x, 11u);
    precise float bx = f16tof32(u & 65535u), by = f16tof32(u >> 16u), bz = f16tof32(v & 65535u);
    precise float ax = f16tof32(w & 65535u), ay = f16tof32(w >> 16u), az = f16tof32(r & 65535u);
    precise float b2 = by * by + bx * bx;
    precise float a2 = ay * ay + ax * ax;
    precise float invB = rsqrt(bz * bz + b2);
    precise float invA = rsqrt(az * az + a2);
    bx = broadcast(control_mul(bx, invB));
    by = broadcast(control_mul(by, invB));
    bz = broadcast(control_mul(bz, invB));
    ax = broadcast(control_mul(ax, invA));
    ay = broadcast(control_mul(ay, invA));
    az = broadcast(control_mul(az, invA));
    precise float cx = control_mul(az, by) - control_mul(ay, bz);
    precise float cy = control_mul(ax, bz) - control_mul(az, bx);
    precise float cz = control_mul(ay, bx) - control_mul(ax, by);
    precise float lo = broadcast(f16tof32(s & 65535u));
    precise float hi = broadcast(f16tof32(s >> 16u));
    cx = broadcast(cx);
    cy = broadcast(cy);
    cz = broadcast(cz);
    if (lane == 0u) {
        uint at = outputOffset + 48u * group.x;
        decoded.Store4(at, asuint(float4(bx, by, bz, lo)));
        decoded.Store4(at + 16u, asuint(float4(ax, ay, az, hi)));
        decoded.Store4(at + 32u, uint4(asuint(float3(cx, cy, cz)), v));
    }
}
