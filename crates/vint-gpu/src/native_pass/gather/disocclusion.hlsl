// SPDX-License-Identifier: GPL-3.0-or-later
// 488b12f581b37bfc, scene-colour history rejection before FSR.
// Table B and both title outputs stay live. Stage the two 10x10 footprints
// together so each clipped-depth decision is made once per halo texel.
#include "common.hlsl"

groupshared uint2 tile[100];

float product(float a, float b)
{
    return ((a == 0.0f) | (b == 0.0f)) ? 0.0f : a * b;
}

[numthreads(8, 8, 1)]
void main(uint3 group : SV_GroupID, uint3 local : SV_GroupThreadID, uint lane : SV_GroupIndex)
{
    uint b = ud[1].y;
    uint params = entry(b, 8u);
    float4 size = WaveReadLaneFirst(asfloat(constants(params, 0u)));
    Texture2D<float4> depth = ResourceDescriptorHeap[slot(b, 1u)];
    Texture2D<uint4> material = ResourceDescriptorHeap[slot(b, 2u)];
    int2 start = int2(group.xy * 8u);
    float lowest = asfloat(0xff7fffffu);
    [unroll] for (uint n = 0; n < 2u; ++n)
    {
        uint i = lane + 64u * n;
        if (i >= 100u)
            continue;
        int2 p = start + int2(i % 10u, i / 10u) - 1;
        float z = depth.Load(int3(p, 0)).x;
        uint bits = material.Load(int3(p, 0)).y;
        uint mask = (bits & 3u) == 1u ? 1u : ((bits & 7u) == 2u ? 4u : 8u);
        // Depth alone is clipped. Even an out-of-bounds material lookup
        // (zero) contributes class 8 at the border.
        bool outside = any(p < 0) | any(size.xy <= float2(p));
        tile[i] = uint2(asuint(outside ? lowest : z), mask);
    }
    GroupMemoryBarrierWithGroupSync();

    int2 xy = start + int2(local.xy);
    int2 winner = 0;
    float nearest = lowest;
    uint current = 0;
    // Equal depths keep the first position in column-major order.
    [unroll] for (uint x = 0; x < 3; ++x)
    {
        [unroll] for (uint y = 0; y < 3; ++y)
        {
            uint2 cell = tile[local.x + x + 10u * (local.y + y)];
            float z = asfloat(cell.x);
            winner = z > nearest ? xy + int2(x, y) - 1 : winner;
            nearest = max(z, nearest);
            current |= cell.y;
        }
    }

    Texture2D<float4> motion = ResourceDescriptorHeap[slot(b, 4u)];
    float2 mv = motion.Load(int3(winner, 0)).xy;
    precise float2 centre = size.zw * (float2(xy) + 0.5f);
    precise float2 velocity = mv * (any(abs(mv) > 0.01f) ? 1.0f : 0.0f);
    precise float2 uv = size.zw * velocity + centre;
    precise float2 previous = uv * size.xy - 0.5f;
    int2 origin = int2(floor(previous));
    float2 f = frac(previous);
    f = select(f >= 1.0f, 0.9999999403953552f, f);
    precise float2 g = 1.0f - f;
    precise float4 weights = float4(product(g.y, g.x), product(g.y, f.x),
                                    product(g.x, f.y), product(f.y, f.x));

    Texture2D<uint4> history = ResourceDescriptorHeap[slot(b, 3u)];
    uint4 matches;
    [unroll] for (uint j = 0; j < 4; ++j)
    {
        int2 p = origin + int2(j & 1u, j >> 1u);
        matches[j] = history.Load(int3(p, 0)).x & current;
    }

    // The previous-depth view and projection are only read on compatible
    // taps. Decode once even when all four history texels participate.
    float4 reject = 1.0f;
    [branch] if (any(matches != 0u))
    {
        Texture2D<float4> oldDepth = ResourceDescriptorHeap[slot(b, 5u)];
        uint view = entry(b, 0u);
        ByteAddressBuffer camera = ResourceDescriptorHeap[rawSlot(view)];
        uint base = WaveReadLaneFirst(bias(view));
        float scale = WaveReadLaneFirst(asfloat(camera.Load(raw_off(base, 8u))));
        float shift = WaveReadLaneFirst(asfloat(camera.Load(raw_off(base, 12u))));
        float threshold = WaveReadLaneFirst(asfloat(constants(params, 1u).y));
        precise float plane = shift + 1.0f;
        precise float linearZ = product(scale, rcp(plane - nearest));
        [unroll] for (uint k = 0; k < 4; ++k)
        {
            [branch] if (matches[k] != 0u)
            {
                int2 p = origin + int2(k & 1u, k >> 1u);
                float z = oldDepth.Load(int3(p, 0)).x;
                precise float inv = rcp(plane - z);
                float delta = saturate(mad(-scale, inv, linearZ));
                reject[k] = threshold < delta ? 1.0f : 0.0f;
            }
        }
    }
    precise float sum = weights.y + weights.x;
    sum = weights.z + sum;
    sum = weights.w + sum;
    float total = product(reject.x, weights.x);
    total = mad(reject.y, weights.y, total);
    total = mad(reject.z, weights.z, total);
    total = mad(reject.w, weights.w, total);
    precise float value = product(total, rcp(sum));

    RWTexture2D<float4> maskOut = ResourceDescriptorHeap[slot(b, 6u)];
    RWTexture2D<float4> weightOut = ResourceDescriptorHeap[slot(b, 7u)];
    maskOut[xy] = asfloat(current).xxxx;
    weightOut[xy] = value.xxxx;
}
