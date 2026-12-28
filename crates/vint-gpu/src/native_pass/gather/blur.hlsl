// SPDX-License-Identifier: GPL-3.0-or-later
// Alpha transmission. Each 8 by 8 group filters a single mip, with a
// six-pixel halo in the direction of the pass. Both PSOs use the original
// raw dimension/exposure tables and leave the intermediate in title memory.
#include "common.hlsl"

groupshared uint2 halo[160];

// Nearest even at every accumulation, including subnormals. A plain
// f32tof16 can round toward zero. For subnormal halves the spacing of
// float32 at 0.5 is exactly one unit of the half significand.
uint4 nearest16(float4 x)
{
    uint4 bits = asuint(x);
    uint4 m = bits & 0x7fffffffu;
    float4 raised = asfloat(m) + 0.5f;
    uint4 sub = asuint(raised) - 0x3f000000u;
    uint4 rounded = (m + 0xfffu + ((m >> 13u) & 1u) - 0x38000000u) >> 13u;
    uint4 h = select(m < 0x38800000u, sub, min(rounded, 0x7c00u));
    h = select(m > 0x7f800000u, f32tof16(asfloat(m)), h);
    return h | ((bits >> 16u) & 0x8000u);
}

float product(float a, float b)
{
    return ((a == 0.0f) | (b == 0.0f)) ? 0.0f : a * b;
}

float3 product(float3 x, float y)
{
    return float3(product(x.x, y), product(x.y, y), product(x.z, y));
}

uint2 encode(float3 colour, float2 gain, float exposure)
{
    precise float3 c = product(colour, gain.x);
    // The original luminance chain permits contraction. Propagating
    // precise into it can move a contribution across a binary16 tie.
    float l = mad(0.0721f, c.b, mad(0.2125f, c.r, product(c.g, 0.7154f)));
    float w = rcp(mad(l, exposure, 1.0f));
    float3 weighted = mad(product(c, w), gain.y, 0.0f);
    bool present = any(c < 0.0f) | any(c > 0.0f);
    uint4 h = nearest16(float4(weighted, present ? w : 0.0f));
    return h.xz | (h.yw << 16u);
}

float4 sampleHalo(uint i)
{
    uint2 pair = halo[i];
    return f16tof32(uint4(pair.x, pair.x >> 16u, pair.y, pair.y >> 16u));
}

// The outer pair always consumes the accumulator of its inner pair.
// Do not fold symmetric taps. Each term rounds independently.
float4 accumulate(float4 sum, uint i, float weight)
{
    float4 next = mad(sampleHalo(i), weight, sum);
#ifdef VINT_BLUR_WAVE
    // A finite half halo bounds every rounded partial sum by 65376.
    // Raising the exponent by 13 makes one f32 step the local f16 step.
    // Clamp to 0.5 for the 2^-24 subnormal grid. Keep the intermediate
    // absolute value to separate the add and subtract without forcing
    // precise arithmetic onto the preceding mad. Restore even a -0 sign.
    uint4 bits = asuint(next);
    float4 m = abs(next);
    float4 step = asfloat(max((bits & 0x7f800000u) + 0x06800000u, 0x3f000000u));
    float4 rounded = abs(m + step) - step;
    return asfloat(asuint(rounded) | (bits & 0x80000000u));
#else
    return f16tof32(nearest16(next));
#endif
}

void filter(uint2 group, uint2 local, bool vertical)
{
    uint a = ud[1].x;
    uint b = ud[1].y;
    uint desc = entry(b, 0u);
    ByteAddressBuffer dims = ResourceDescriptorHeap[rawSlot(desc)];
    uint base = WaveReadLaneFirst(bias(desc));
    uint level = ud[1].z << 5u;
    uint2 extent = WaveReadLaneFirst(uint2(dims.Load(raw_off(base, level)),
                                         dims.Load(raw_off(base, level + 4u))));
    desc = entry(a, 38u);
    ByteAddressBuffer values = ResourceDescriptorHeap[rawSlot(desc)];
    base = WaveReadLaneFirst(bias(desc));
    float2 gain = WaveReadLaneFirst(asfloat(uint2(values.Load(raw_off(base, 0u)),
                                                values.Load(raw_off(base, 4u)))));
    float exposure = 0.0f;
    if (WaveReadLaneFirst(constants(entry(b, 3u), 3u).z) != 0u)
    {
        Texture2D<float4> light = ResourceDescriptorHeap[slot(a, 159u)];
        exposure = WaveReadLaneFirst(light.Load(int3(0, 0, 0)).x);
    }

    Texture2D<float4> source = ResourceDescriptorHeap[slot(b, 1u)];
    uint2 xy = group * 8u + local;
    uint axis = vertical ? local.y : local.x;
    uint across = vertical ? local.x : local.y;
    uint first = axis * 8u + across;
    int2 step = vertical ? int2(0, 1) : int2(1, 0);
#ifdef VINT_BLUR_WAVE
    uint bad = 0u;
#endif
    [unroll] for (uint k = 0; k < 3; ++k)
    {
        if (k != 2u || axis < 4u)
        {
            int2 p = int2(xy) + (int(k) * 8 - 6) * step;
            p = clamp(p, 0, int2(extent) - 1);
            uint2 encoded = encode(source.Load(int3(p, 0)).rgb, gain, exposure);
#ifdef VINT_BLUR_WAVE
            // Adding one to either exponent sets that half's sign bit
            // exactly for infinity or NaN. The two fields cannot carry.
            uint2 exponents = (encoded & 0x7c007c00u) + 0x04000400u;
            bad |= exponents.x | exponents.y;
#endif
            halo[first + k * 64u] = encoded;
        }
    }
#ifdef VINT_BLUR_WAVE
    // Both kernels require one 64-lane wave. Include the border lanes
    // before any early return, since a neighbour can use their halo.
    bool anyBad = WaveActiveAnyTrue((bad & 0x80008000u) != 0u);
#endif
    GroupMemoryBarrierWithGroupSync();
    if (any(xy >= extent))
        return;

    static const uint weights[7] = { 12759u, 12611u, 12208u, 11406u, 10337u, 8916u, 7250u };
    uint centre = first + 48u;
    float16_t4 initial = float16_t4(sampleHalo(centre)) * float16_t(f16tof32(weights[0]));
    float4 sum = float4(initial);
#ifdef VINT_BLUR_WAVE
    [branch] if (anyBad)
    {
        [unroll] for (uint tap = 1u; tap <= 6u; ++tap)
        {
            float weight = f16tof32(weights[tap]);
            sum = f16tof32(nearest16(mad(sampleHalo(centre + tap * 8u), weight, sum)));
            sum = f16tof32(nearest16(mad(sampleHalo(centre - tap * 8u), weight, sum)));
        }
    }
    else
#endif
    [unroll] for (uint tap = 1u; tap <= 6u; ++tap)
    {
        float weight = f16tof32(weights[tap]);
        sum = accumulate(sum, centre + tap * 8u, weight);
        sum = accumulate(sum, centre - tap * 8u, weight);
    }

    float inv = f16tof32(nearest16(rcp(max(sum.w, f16tof32(1678u))).xxxx).x);
    float16_t2 rg = float16_t2(sum.rg) * float16_t(inv);
    float blue = mad(sum.b, inv, 0.0f);
    RWTexture2D<float4> destination = ResourceDescriptorHeap[slot(b, 2u)];
    destination[xy] = float4(float2(rg), blue, 1.0f);
}

[WaveSize(64)]
[numthreads(8, 8, 1)]
void horizontal(uint3 group : SV_GroupID, uint3 local : SV_GroupThreadID)
{
    filter(group.xy, local.xy, false);
}

[WaveSize(64)]
[numthreads(8, 8, 1)]
void vertical(uint3 group : SV_GroupID, uint3 local : SV_GroupThreadID)
{
    filter(group.xy, local.xy, true);
}
