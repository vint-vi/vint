// SPDX-License-Identifier: GPL-3.0-or-later
// One 64x64 camera tile per group. Keep the translated slot map, sampler,
// integer histogram, and order of the 64 floating-point contributions.
#include "common.hlsl"

// Preserve the console's legacy product, including 0 times NaN or infinity.
precise float product(float a, float b)
{
    return ((a == 0.0f) | (b == 0.0f)) ? 0.0f : a * b;
}

precise float3 product(float3 a, float3 b)
{
    return float3(product(a.x, b.x), product(a.y, b.y), product(a.z, b.z));
}

float4 settings(uint desc, uint row)
{
    return asfloat(WaveReadLaneFirst(constants(desc, row)));
}

struct Curve
{
    float3 start;
    float3 middle;
    float3 rise;
    float3 fall;
};

// Allow mad in the colour curves and bin arithmetic to contract as it
// does in the translated control. Forcing precise on a consumer of the
// histogram propagates backwards through LDS and changes bin boundaries.
Curve curve(float3 a, float3 b, float3 c, float blend, float floorValue)
{
    float3 start = max(floorValue, a);
    float3 centre = max(floorValue, b);
    float3 end = max(floorValue, c);
    float3 delta = mad(end + start, 0.5f, -centre);
    float3 middle = mad(blend, delta, centre);
    Curve result;
    result.start = start;
    result.middle = middle;
    result.rise = middle - start;
    result.fall = end - middle;
    return result;
}

float3 evaluate(Curve c, float t, float first, float last)
{
    float3 lo = mad(c.rise, first, c.start);
    float3 hi = mad(c.fall, last, c.middle);
    return mad(hi - lo, t, lo);
}

precise float radial(float dx, float dy, float2 scale, float strength, float4 axes, float4 shape)
{
    precise float y = product(scale.y, mad(axes.w, dy, product(axes.z, dx)));
    precise float x = product(scale.x, mad(axes.y, dy, product(axes.x, dx)));
    precise float d = mad(x, x, mad(y, y, -shape.x));
    precise float p = max(0.0f, product(shape.w, d));
    precise float edge;
    if (p < 1.0f)
        edge = 1.0f - exp2(product(-10.0f, p));
    else
        edge = 0.9980499744f + (p - 1.0f > 0.0f ? exp2(product(10.0f, p - 2.0f)) : 0.0f);
    return saturate(product(strength, edge));
}

// Each lane owns a private 32-bin histogram. For a fixed bin the 64
// addresses are a permutation of [64*bin,64*bin+63]. XOR also separates
// banks when the first 32 lanes read different bins of the same source.
groupshared uint histogram[32 * 64];
uint address(uint bin, uint lane)
{
    return (65u * bin) ^ lane;
}

uint packContribution(float scaled, float weight)
{
    uint count = uint(product(512.0f, weight));
    uint value = uint(product(scaled, weight));
    return (value << 16u) | (count & 65535u);
}

void accumulate(uint lane, float3 color, float2 limits, float logLow, float invRange)
{
    float lum = mad(0.2125f, color.r, product(0.7154f, color.g));
    lum = mad(0.0721f, color.b, lum);
    float clipped = min(max(limits.x, lum), limits.y);
    float t = product(invRange, log2(1.0e-8f + clipped) - logLow);
    float scaled = product(512.0f, t);
    float z = product(31.0f, saturate(t));
    float f = frac(z);
    f = f >= 1.0f ? 0.9999999404f : f;
    uint first = min(31u, uint(z));
    uint next = min(31u, first + 1u);
    // The two adds can coincide at the upper endpoint. Preserve both,
    // with unsigned packed arithmetic and no cross-lane atomics.
    histogram[address(first, lane)] += packContribution(scaled, 1.0f - f);
    histogram[address(next, lane)] += packContribution(scaled, f);
}

[WaveSize(64)]
[numthreads(64, 1, 1)]
void main(uint3 group : SV_GroupID, uint lane : SV_GroupIndex)
{
    uint table = ud[1].y;
    uint desc = entry(table, 4u);
    uint4 camera = WaveReadLaneFirst(constants(desc, 15u));
    float2 step = asfloat(camera.xy);
    uint2 origin = group.xy << 6u;
    uint2 end = min(camera.zw, origin + 64u);
    Texture2D<float4> exposure = ResourceDescriptorHeap[slot(table, 0u)];
    float2 limits = WaveReadLaneFirst(exposure.Load(int3(4, 0, 0)).yz);
    precise float logLow = log2(1.0e-8f + limits.x);
    precise float logHigh = log2(1.0e-8f + limits.y);
    precise float invRange = 1.0f / max(1.0e-8f, logHigh - logLow);

    [unroll]
    for (uint i = 0; i < 32u; ++i)
        histogram[address(i, lane)] = 0u;

    // Fully clipped groups still publish an empty grid. Only touch the
    // sample resources for groups with at least one camera pixel.
    [branch]
    if (all(origin < end))
    {
        float4 layer = settings(desc, 0u);
        float4 centre = settings(desc, 1u);
        float strength = settings(desc, 2u).w;
        float4 axes = settings(desc, 3u);
        float4 shape = settings(desc, 4u);
        float4 v0 = settings(desc, 5u);
        float4 v1 = settings(desc, 6u);
        float4 v2 = settings(desc, 7u);
        float4 vScale = settings(desc, 8u);
        float4 h0 = settings(desc, 9u);
        float4 h1 = settings(desc, 10u);
        float4 h2 = settings(desc, 11u);
        float4 hScale = settings(desc, 12u);
        float4 adjust = settings(desc, 13u);
        float floorValue = settings(desc, 14u).x;
        float3 v = WaveReadLaneFirst(exposure.Load(int3(2, 0, 0)).xyz);
        float3 h = WaveReadLaneFirst(exposure.Load(int3(3, 0, 0)).xyz);
        Curve vertical = curve(mad(vScale.z, v.x, v0.xyz), mad(vScale.w, v.y, v1.xyz),
                               mad(h0.x, v.z, v2.xyz), adjust.z, floorValue);
        Curve horizontal = curve(mad(hScale.w, h.x, h0.yzw), mad(adjust.x, h.y, h1.yzw),
                                 mad(adjust.y, h.z, h2.yzw), adjust.w, floorValue);
        uint gainEntry = entry(ud[1].x, 4u);
        ByteAddressBuffer gainBuffer = ResourceDescriptorHeap[rawSlot(gainEntry)];
        float gain = asfloat(WaveReadLaneFirst(gainBuffer.Load(min(bias(gainEntry), RAW_MAX_OFFSET))));
        Texture2D<float4> scene = ResourceDescriptorHeap[slot(table, 1u)];
        uint2 begin = origin + uint2(lane & 7u, lane >> 3u);
        // Clamp the loop limits to the actual viewport. This avoids the
        // driver's 8x8 full unroll and skips padding in the final tile.
        [loop]
        for (uint y = begin.y; y < end.y; y += 8u)
        {
            precise float cy = 0.5f + float(y);
            precise float t = product(step.y, cy);
            precise float dy = mad(step.y, cy, -centre.y);
            precise float firstY = saturate(v0.w + saturate(product(vScale.y, t)));
            precise float lastY = saturate(saturate(product(vScale.x, saturate(mad(step.y, cy, -v1.w)))) - v2.w);
            float3 verticalGain = evaluate(vertical, t, firstY, lastY);
            [loop]
            for (uint x = begin.x; x < end.x; x += 8u)
            {
                precise float cx = 0.5f + float(x);
                precise float s = product(step.x, cx);
                precise float firstX = saturate(h1.x + saturate(product(hScale.z, s)));
                precise float lastX = saturate(saturate(product(hScale.y, saturate(mad(step.x, cx, -h2.x)))) - hScale.x);
                float3 horizontalGain = evaluate(horizontal, s, firstX, lastX);
                float2 uv = float2(s, t);
                precise float3 base = scene.SampleLevel(s0, uv, 0.0f).xyz;
                float3 rgb = product(product(verticalGain, base), horizontalGain);
                [branch]
                if (asuint(layer.x) != 0u)
                {
                    precise float mask = 0.0f;
                    if (asuint(strength) != 0u)
                        mask = radial(s - centre.x, dy, centre.zw, strength, axes, shape);
                    precise float blend = saturate(mad(mask, layer.y, layer.x));
                    Texture2D<float4> overlay = ResourceDescriptorHeap[slot(table, 2u)];
                    precise float3 other = overlay.SampleLevel(s0, uv, 0.0f).xyz;
                    rgb = mad(other - rgb, blend, rgb);
                }
                accumulate(lane, product(gain.xxx, rgb), limits, logLow, invRange);
            }
        }
    }

    GroupMemoryBarrierWithGroupSync();
    if (lane < 32u)
    {
        // In the original histogram the lanes are stored in x-major
        // order but visited in y-major order. Here that is just 0..63.
        precise float range = 1.0f / invRange;
        float sum = 0.0f;
        float count = 0.0f;
        [loop]
        for (uint source = 0u; source < 64u; ++source)
        {
            uint pair = histogram[address(lane, source)];
            float weight = float(pair & 65535u) * (1.0f / 512.0f);
            // The packed high word is unsigned. An explicit magnitude
            // keeps its exact scale separate from the following mad.
            float value = abs(float(pair >> 16u) * (1.0f / 512.0f));
            float adjusted = mad(product(weight, logLow), invRange, value);
            sum = mad(adjusted, range, sum);
            count = mad(1.0f / 512.0f, float(pair & 65535u), count);
        }
        RWTexture3D<float4> grid = ResourceDescriptorHeap[slot(table, 3u)];
        grid[uint3(group.xy, lane)] = float4(sum, count, sum, sum);
    }
}
