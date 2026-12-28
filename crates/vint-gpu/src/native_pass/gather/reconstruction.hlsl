// SPDX-License-Identifier: GPL-3.0-or-later
// Classified no-alpha raymarch reconstruction. The tile list selects
// one 8x8 region of full-resolution pixels per indirect group.
#include "common.hlsl"
SamplerState s2 : register(s2);
SamplerState s3 : register(s3);

uint2 rawView(uint table, uint index)
{
    uint d = entry(table, index);
    uint resource = select((d >> 31u) != 0u, 606783u, min(d, NULL_VIEW_SLOT));
    return uint2(resource, WaveReadLaneFirst(bias(d)));
}

float field(uint2 view, uint offset)
{
    ByteAddressBuffer buffer = ResourceDescriptorHeap[view.x];
    return asfloat(WaveReadLaneFirst(buffer.Load(raw_off(view.y, offset))));
}

float3 fields(uint2 view, uint offset)
{
    return float3(field(view, offset), field(view, offset + 4u), field(view, offset + 8u));
}

float4 settings(uint desc, uint row)
{
    bool sharedView = (desc >> 31u) != 0u;
    uint index = select(sharedView, 606783u, min(desc, NULL_VIEW_SLOT));
    ByteAddressBuffer data = ResourceDescriptorHeap[index];
    uint base = select(sharedView, desc << 4u, 0u);
    return asfloat(WaveReadLaneFirst(data.Load4(min(base + row * 16u, RAW_MAX_OFFSET))));
}

float product(float a, float b)
{
    return select((a == 0.0f) | (b == 0.0f), 0.0f, a * b);
}

float3 times(float3 a, float b)
{
    return float3(product(a.x, b), product(a.y, b), product(a.z, b));
}

float3 multiply(float3 a, float3 b)
{
    return float3(product(a.x, b.x), product(a.y, b.y), product(a.z, b.z));
}

float lengthSquared(float3 v)
{
    return mad(v.z, v.z, mad(v.x, v.x, v.y * v.y));
}

float3 unitDirection(float3 v)
{
    return times(v, rsqrt(lengthSquared(v)));
}

float median3(float v, float lo, float hi)
{
    float a = min(v, lo);
    bool nan = any(asuint(abs(float3(v, lo, hi))) > 0x7f800000u);
    return select(nan, min(a, hi), max(a, min(max(v, lo), hi)));
}

float3 bound3(float3 v, float3 lo, float3 hi)
{
    return float3(median3(v.x, lo.x, hi.x), median3(v.y, lo.y, hi.y), median3(v.z, lo.z, hi.z));
}

// Row-major locations in a 5x5 kernel. The first seventeen include the
// central square and alternate outer taps. The other eight fill the ring
// when the first group of taps cannot reconstruct a non-centre pixel.
static const uint taps[50] = {
    1, 3, 5, 6, 7, 8, 9, 11, 12, 13, 15, 16, 17, 18, 19, 21, 23,
    0, 2, 4, 6, 7, 8, 10, 11, 12, 13, 14, 16, 17, 18, 20, 22, 24,
    0, 2, 4, 10, 14, 20, 22, 24,
    1, 3, 5, 9, 15, 19, 21, 23
};

int2 tapOffset(uint i)
{
    uint location = taps[i];
    return int2(location % 5u, location / 5u) - 2;
}

uint2 subsample(uint phase)
{
    if (phase < 4u)
        return uint2((phase ^ (phase >> 1u)) & 1u, phase >> 1u);
    // Preserve the translated table's 32-bit address arithmetic and
    // out-of-range words even for invalid floating-point selectors.
    uint i = (phase + 1u) & 0x1fffffffu;
    if (i == 0u)
        return uint2(0xbf810000u, 108u);
    if (i <= 4u)
    {
        uint j = i - 1u;
        return uint2((j ^ (j >> 1u)) & 1u, j >> 1u);
    }
    if (i < 55u)
        return asuint(tapOffset(i - 5u));
    return uint2(select(i == 55u, 0xbf810000u, 0xbf9f0000u), 0xbf9f0000u);
}

struct Pixel
{
    uint a, b, desc;
    float4 size;
    float2 halfSize;
    uint2 xy;
    float2 uv;
    float depth;
    float farDepth;
    float3 ray;
    float3 direction;
};

// The half-resolution footprint is an 8x8 square with a two-texel border.
// Interleave each texel's light, scatter and motion vectors. The
// 17 to 25 visits per output pixel can each use three full-width LDS
// reads, without resampling motion at every visit.
groupshared float4 samples[192];

void loadTile(Pixel c, uint2 tile, uint2 local, Texture2D<float4> ids)
{
    int2 pos = int2(tile * 4u + local) - 2;
    uint at = local.y * 8u + local.x;
    float4 light = 0.0f;
    float4 scatter = 0.0f;
    float3 motion = 0.0f;
    uint2 sampleXY = uint2(pos) * 2u;
    if (all(pos >= 0) && all(float2(pos) < c.halfSize))
    {
        Texture2D<float4> radiance = ResourceDescriptorHeap[slot(c.b, 12u)];
        Texture2D<float4> material = ResourceDescriptorHeap[slot(c.b, 3u)];
        float2 record = ids.Load(int3(pos, 0)).xy;
        float3 rgb = radiance.Load(int3(pos, 0)).xyz;
        scatter = float4(material.Load(int3(pos, 0)).xyz, record.y);
        float scale = field(rawView(c.a, 6u), 0u);
        sampleXY += subsample(uint(record.x));
        light.xyz = times(rgb, scale);
    }
    if (all(pos >= 0) && !any(c.halfSize <= float2(pos)))
    {
        Texture2D<float4> velocity = ResourceDescriptorHeap[slot(c.b, 9u)];
        motion = velocity.Load(int3(pos, 0)).xyw;
    }
    // Carry the absolute sample location in the two spare words. This
    // decodes the selector and forms the coordinates once per input
    // texel, even when all four full-resolution lanes revisit it.
    light.w = asfloat(sampleXY.x);
    samples[at * 3u] = light;
    samples[at * 3u + 1u] = scatter;
    samples[at * 3u + 2u] = float4(motion, asfloat(sampleXY.y));
    GroupMemoryBarrierWithGroupSync();
}

struct Pair
{
    float3 light, scatter;
};

struct Neighbours
{
    Pair current;
    Pair sum;
    Pair square;
    float support;
    float2 motion;
};

Neighbours collect(Pixel c, uint2 halfPixel, uint2 local, bool center)
{
    Neighbours n = (Neighbours)0;
    Pair nearest = (Pair)0;
    float nearestWeight = 0.0f;
    float largest = 0.0f;
    float weight = 0.0f;
    uint phase = uint(settings(c.desc, 24u).x) & 1u;
    float depthScale = settings(c.desc, 79u).z;
    [loop] for (uint i = 0u; i < 25u; ++i)
    {
        if (i == 17u && (weight > 0.0f || center || !(c.farDepth < c.depth)))
            break;
        uint index = select(i < 17u, i + 17u * phase, i + 17u + 8u * phase);
        int2 offset = tapOffset(index);
        int2 samplePos = int2(halfPixel) + offset;
        if (any(samplePos < 0) || any(c.halfSize <= float2(samplePos)))
            continue;

        int2 within = int2(local >> 1u) + offset + 2;
        uint at = uint(within.y * 8 + within.x);
        float4 light = samples[at * 3u];
        float4 scatter = samples[at * 3u + 1u];
        float4 flow = samples[at * 3u + 2u];
        n.motion = select(flow.z > largest, flow.xy, n.motion);
        largest = max(flow.z, largest);

        float2 delta = float2(asint(c.xy - asuint(float2(light.w, flow.w))));
        float r = mad(delta.y, delta.y, delta.x * delta.x);
        float falloff = 1.0f / mad(r, r, 1.0f);
        float diff = abs(scatter.w - c.depth);
        float relative = product(diff, 1.0f / scatter.w);
        if (!center)
        {
            // Clamp the negative term before the add. This preserves
            // the translated rounding point when the driver contracts
            // a multiply and add across the zero check in product().
            float w = saturate(max(product(-depthScale, relative), -1.0f) + 1.0f);
            float scaled = product(w, falloff);
            weight = mad(w, falloff, weight);
            n.current.light = mad(scaled, light.xyz, n.current.light);
            n.current.scatter = mad(scaled, scatter.xyz, n.current.scatter);
        }
        if (saturate(relative * -2.0f + 1.0f) > 0.0f ||
            (c.farDepth < c.depth && c.farDepth < scatter.w))
        {
            float w = 1.0f / mad(r, 2.0f, 1.0f);
            n.support += w;
            n.sum.light = mad(w, light.xyz, n.sum.light);
            n.sum.scatter = mad(w, scatter.xyz, n.sum.scatter);
            n.square.light = mad(light.xyz * light.xyz, w, n.square.light);
            n.square.scatter = mad(scatter.xyz * scatter.xyz, w, n.square.scatter);
        }
        float candidate = product(falloff, 1.0f / (1.0f + diff));
        nearest.light = select(candidate > nearestWeight, light.xyz, nearest.light);
        nearest.scatter = select(candidate > nearestWeight, scatter.xyz, nearest.scatter);
        nearestWeight = max(candidate, nearestWeight);
    }
    if (!center && weight > 0.0f)
    {
        n.current.light = times(n.current.light, 1.0f / weight);
        n.current.scatter = times(n.current.scatter, 1.0f / weight);
    }
    else
        n.current = nearest;
    return n;
}

struct Axis
{
    float3 pos;
    float3 weight;
    float2 bilinear;
};

Axis historyAxis(float uv, float extent, float stepSize)
{
    float pointAt = mad(extent, uv, -0.5f);
    float left = floor(pointAt);
    float origin = 0.5f + left;
    float t = mad(extent, uv, -origin);
    float square = t * t;
    float offset = mad(t, t, -t);
    float halfT = product(0.5f, t);
    float first = mad(t, t, -0.5f * mad(t, square, t));
    float third = product(halfT, offset);
    float middle = mad(-halfT, offset, 1.0f) - first;
    float before = 1.0f + mad(1.5f, product(square, t), -product(2.5f, square));
    float middlePos = mad(middle - before, 1.0f / middle, origin);
    Axis axis;
    axis.pos = times(float3(left - 0.5f, middlePos, left + 2.5f), stepSize);
    axis.weight = float3(first, middle, third);
    axis.bilinear = float2(product(left + 1.0f, stepSize), pointAt - left);
    return axis;
}

float integrate(float4 values, float4 w)
{
    // D3D gather returns lower left, lower right, upper right, upper left.
    float lower = mad(values.x, w.x, product(values.y, w.y));
    return mad(values.z, w.z, mad(values.w, w.w, lower));
}

struct Footprint
{
    float4 red, green, blue;
    float4 weights;
    bool valid;
};

Footprint historyFootprint(Pixel c, float2 uv, float2 t, float tolerance)
{
    Texture2D<float4> depths = ResourceDescriptorHeap[slot(c.b, 13u)];
    Texture2D<float4> transmittance = ResourceDescriptorHeap[slot(c.b, 11u)];
    float4 d = depths.GatherRed(s0, uv);
    Footprint f;
    f.red = transmittance.GatherRed(s0, uv);
    f.green = transmittance.GatherGreen(s0, uv);
    f.blue = transmittance.GatherBlue(s0, uv);

    float4 margin = float4(times(d.xyz, tolerance), product(tolerance, d.w));
    bool4 nearDepth = abs(d - c.depth) < margin;
    bool4 above = (c.farDepth < c.depth) & !(c.farDepth >= d);
    bool4 dark = (f.red < 0.05f) & (f.green < 0.05f) & (f.blue < 0.05f);
    float2 inv = 1.0f - t;
    float4 w = float4(product(inv.x, t.y), product(t.y, t.x),
                      product(inv.y, t.x), product(inv.y, inv.x));
    w = select(nearDepth | above | dark, w, 0.0f);
    f.valid = any(w > 0.0f);
    // The translated normalization rounds each row before adding them.
    // A plain (x+y)+(z+w) gets reassociated to ((x+y)+z)+w by DXC.
    float lower = mad(float(w.x > 0.0f), w.x, w.y);
    float upper = mad(float(w.z > 0.0f), w.z, w.w);
    float norm = 1.0f / (lower + upper);
    f.weights = float4(times(w.xyz, norm), product(w.w, norm));
    return f;
}

float2 fraction(float2 v)
{
    float2 t = frac(v);
    return select(t >= 1.0f, asfloat(0x3f7fffffu), t);
}

struct Tap
{
    Pair prev;
    float weight;
};

Tap historyTap(Pixel c, float2 pos, float2 stepSize, float tolerance, float weight)
{
    float2 p = mad(pos, c.size.zw, -0.5f);
    float2 corner = floor(p) + 1.0f;
    float2 uv = float2(product(corner.x, stepSize.x), product(corner.y, stepSize.y));
    Footprint f = historyFootprint(c, uv, fraction(p), tolerance);
    Tap tap = (Tap)0;
    if (f.valid)
    {
        Texture2D<float4> light = ResourceDescriptorHeap[slot(c.b, 7u)];
        tap.prev.scatter = float3(integrate(f.red, f.weights), integrate(f.green, f.weights),
                                  integrate(f.blue, f.weights));
        tap.prev.light = float3(integrate(light.GatherRed(s0, uv), f.weights),
                                integrate(light.GatherGreen(s0, uv), f.weights),
                                integrate(light.GatherBlue(s0, uv), f.weights));
        tap.weight = weight;
    }
    return tap;
}

void accumulate(inout Pair prev, Tap tap)
{
    prev.light = mad(tap.prev.light, tap.weight, prev.light);
    prev.scatter = mad(tap.weight, tap.prev.scatter, prev.scatter);
}

float luminance(float3 v)
{
    return mad(0.0721f, v.z, mad(0.2125f, v.x, product(0.7154f, v.y)));
}

float3 clipHistory(float3 prev, float3 sum, float3 square, float inverse, out float3 deviation)
{
    float3 mean = times(sum, inverse);
    deviation = sqrt(abs(mad(inverse, square, -(mean * mean))));
    float3 lo = mad(inverse, sum, -(deviation + deviation));
    float3 hi = mad(2.0f, deviation, mean);
    return bound3(prev, lo, hi);
}

float reproject(Pixel c, inout Neighbours n, bool center)
{
    float2 prevUV = n.motion + c.uv;
    if (!all(prevUV < 1.0f) || !all(prevUV > 0.0f) || !(n.support > 0.0f) ||
        settings(c.desc, 29u).w <= 0.0f)
        return 0.0f;

    // Preserve the five depth-gated cubic taps in accumulation order.
    // The sixth footprint is bilinear and carries the history age.
    float2 stepSize = 1.0f / c.size.zw;
    Axis x = historyAxis(prevUV.x, c.size.z, stepSize.x);
    Axis y = historyAxis(prevUV.y, c.size.w, stepSize.y);
    float tolerance = settings(c.desc, 79u).w;
    Tap top = historyTap(c, float2(x.pos.y, y.pos.x), stepSize, tolerance, product(x.weight.y, y.weight.x));
    Pair prev;
    prev.light = times(top.prev.light, top.weight);
    prev.scatter = times(top.prev.scatter, top.weight);
    Tap left = historyTap(c, float2(x.pos.x, y.pos.y), stepSize, tolerance, product(y.weight.y, x.weight.x));
    accumulate(prev, left);
    Tap mid = historyTap(c, float2(x.pos.y, y.pos.y), stepSize, tolerance, product(y.weight.y, x.weight.y));
    accumulate(prev, mid);
    Tap right = historyTap(c, float2(x.pos.z, y.pos.y), stepSize, tolerance, product(y.weight.y, x.weight.z));
    accumulate(prev, right);
    Tap bottom = historyTap(c, float2(x.pos.y, y.pos.z), stepSize, tolerance, product(x.weight.y, y.weight.z));
    accumulate(prev, bottom);
    float total = (((left.weight + top.weight) + mid.weight) + right.weight) + bottom.weight;
    if (total > 0.0f || total < 0.0f)
    {
        prev.light = times(prev.light, 1.0f / total);
        prev.scatter = times(prev.scatter, 1.0f / total);
    }
    prev.light = max(0.0f, prev.light);
    prev.scatter = max(0.0f, prev.scatter);

    float2 uv = float2(x.bilinear.x, y.bilinear.x);
    Footprint f = historyFootprint(c, uv, float2(x.bilinear.y, y.bilinear.y), tolerance);
    if (!f.valid)
        return 0.0f;
    Texture2D<float4> transmittance = ResourceDescriptorHeap[slot(c.b, 11u)];
    float frames = mad(3.0f, integrate(transmittance.GatherAlpha(s0, uv), f.weights), 1.0f);
    if (!(frames > 0.0f))
        return 0.0f;

    int age = min(4, int(ceil(frames)) + int(center));
    float inverse = 1.0f / n.support;
    float3 exposure = times(prev.light, field(rawView(c.a, 13u), 0u));
    float3 spread, ignored;
    float3 clipped = clipHistory(exposure, n.sum.light, n.square.light, inverse, spread);
    float3 scatter = clipHistory(prev.scatter, n.sum.scatter, n.square.scatter, inverse, ignored);
    float variation = mad(0.1442f, spread.z, mad(0.425f, spread.x, product(1.4308f, spread.y)));
    float excess = abs(luminance(exposure) - luminance(clipped)) - variation;
    float reject = saturate(product(1.0f / variation, excess));
    float retain = select(center, 1.0f - 1.0f / float(age), 1.0f);
    float blend = mad(reject, 0.2f - retain, retain);
    n.current.scatter = mad(scatter - n.current.scatter, blend, n.current.scatter);
    n.current.light = mad(blend, clipped - n.current.light, n.current.light);
    return (1.0f / 3.0f) * float(age - 1);
}

float inner(float3 a, float3 b)
{
    return mad(a.z, b.z, mad(a.x, b.x, product(a.y, b.y)));
}

float3 sampleProfile(Pixel c, float height)
{
    Texture1D<float4> profile = ResourceDescriptorHeap[slot(c.a, 89u)];
    float u = exp2(product(0.25f, log2(product(0.000125f, height))));
    return profile.SampleLevel(s2, u, 0.0f).xyz;
}

struct Lobe
{
    float3 color;
    float strength;
    float lookup;
};

Lobe readLobe(Pixel c, float cosine)
{
    // Keep the original approximation near the horizon. The two profile
    // lookups use different signs and extents of the same angle.
    float x = abs(cosine);
    float p = mad(x, -0.0187292993f, 0.0742610022f);
    p = mad(x, p, -0.212114394f);
    p = mad(x, p, 1.57072878f);
    float root = sqrt(1.0f - x);
    float angle = root * p;
    float reflected = mad(-root, p, 3.14159274f);
    float arc = select(cosine <= 0.0f, angle, reflected);
    float y = saturate(product(2.86478901f, select(x >= 0.0f, angle, reflected)));
    float2 uv = float2(select(cosine > 0.0f, 0.4375f, 0.5625f), y);
    Texture2D<float4> profile = ResourceDescriptorHeap[slot(c.a, 34u)];
    float2 scale = settings(c.desc, 71u).xy;
    Lobe lobe;
    lobe.color = profile.SampleLevel(s2, uv, 0.0f).xyz;
    lobe.strength = select(cosine > 0.0f, scale.x, scale.y);
    lobe.lookup = saturate(product(1.9098593f, arc - 0.52359879f));
    return lobe;
}

float3 lobeColor(Pixel c, Lobe lobe, float3 gain, bool second)
{
    float3 color = 0.0f;
    if (select(second, gain.x > 0.0f, !(gain.x <= 0.0f)))
    {
        Texture2D<float4> profile = ResourceDescriptorHeap[slot(c.a, 34u)];
        float2 uv = float2(product(0.3125f, gain.y), lobe.lookup);
        color = times(profile.SampleLevel(s2, uv, 0.0f).xyz, gain.x);
    }
    if (select(second, gain.z > 0.0f, !(gain.z <= 0.0f)))
        color = mad(times(lobe.color, gain.z), lobe.strength, color);
    return color;
}

float phaseFunction(float cosine, float g, float density, float lower, bool second, out float base)
{
    float h = product(0.666666687f, g);
    float angle = select(second, -(cosine + cosine), product(-2.0f, cosine));
    float a = mad(g, angle, mad(g, g, 1.0f));
    float b = mad(g, -product(1.33333337f, cosine), mad(h, h, 1.0f));
    base = product(mad(-g, g, 1.0f), 1.0f / exp2(product(1.5f, log2(a))));
    float extra = product(mad(-h, h, 1.0f), 1.0f / exp2(product(1.5f, log2(b))));
    return max(lower, product(0.0795774683f, mad(extra, density, base)));
}

void applyLayer(inout Pair state, float3 scatter, float3 extinction)
{
    float3 transmittance = exp2(times(extinction, -1.44269502f));
    float3 emission = multiply(multiply(scatter, 1.0f - transmittance), 1.0f / max(1e-6f, extinction));
    state.light = mad(emission, state.scatter, state.light);
    state.scatter = multiply(transmittance, state.scatter);
}

Pair atmosphere(Pixel c, Pair state, float4 distance)
{
    Texture2DArray<float4> noise = ResourceDescriptorHeap[slot(c.a, 75u)];
    int2 n = int2(c.xy) & 63;
    float2 jitter = float2(noise.Load(int4(n, 0, 0)).x, noise.Load(int4(n.yx, 0, 0)).x);
    float horizon = max(0.0f, c.direction.z);
    float mip = product(4.0f, saturate(product(5.00000048f, 0.199999988f - horizon)));
    uint2 fog = rawView(c.a, 8u);
    uint2 source = rawView(c.a, 9u);
    float frame = float(asuint(field(source, 1520u)) & 15u);
    float3 origin = settings(entry(c.b, 27u), 12u).xyz;
    float3 center = float3(-field(fog, 600u), -field(fog, 604u), distance.z) - origin;
    float4 frequency = settings(c.desc, 81u);
    float4 shell = settings(c.desc, 82u);
    float4 control = settings(c.desc, 83u);
    float projected = inner(center, c.direction);
    float t = sqrt(mad(projected, projected, shell.z - lengthSquared(center))) - projected;
    float2 pos = mad(t, c.direction.xy, -origin.xy);
    float2 delta = mad(0.0015f, fraction(mad(0.618034005f, frame, jitter)), -0.00075f);
    float2 uv0 = mad(2.0f, mad(frequency.w, pos, shell.xy), delta);
    float2 uv1 = mad(frequency.z, pos, shell.xy + delta);
    Texture2D<float4> clouds = ResourceDescriptorHeap[slot(c.a, 44u)];
    float2 coverage = clouds.SampleLevel(s1, uv0, mip).xy;
    float mix = clouds.SampleLevel(s1, uv1, mip).z;
    float d = saturate(mad(product(coverage.y, 1.0f - mix), control.y,
                           product(control.x, product(coverage.x, mix))));
    float density = d * d;
    uint lights = entry(c.a, 99u);
    float cosine0 = inner(settings(lights, 9u).xyz, c.direction);
    float cosine1 = inner(settings(lights, 10u).xyz, c.direction);
    float3 gain = settings(c.desc, 42u).xyz;
    Lobe lobe0 = readLobe(c, cosine0);
    float3 color0 = lobeColor(c, lobe0, gain, false);
    Lobe lobe1 = readLobe(c, cosine1);
    float3 color1 = lobeColor(c, lobe1, gain, true);

    float lower = settings(c.desc, 135u).w;
    float base, ignored;
    float phase0 = phaseFunction(cosine0, control.z, density, lower, false, base);
    float phase1 = phaseFunction(cosine1, control.z, density, lower, true, ignored);
    float3 ambient = times(fields(rawView(c.a, 11u), 72u), settings(c.desc, 35u).w);
    float3 profile = multiply(settings(c.desc, 69u).xyz, sampleProfile(c, settings(c.desc, 84u).w));
    float3 incident0 = multiply(fields(source, 1240u), profile);
    float3 incident1 = multiply(fields(source, 1264u), profile);
    float strength0 = field(source, 1252u);
    float strength1 = field(source, 1256u);
    float3 light = mad(strength0, multiply(incident0, phase0 + color0), ambient);
    light = mad(strength1, multiply(incident1, phase1 + color1), light);
    float3 scatter = multiply(times(settings(c.desc, 54u).xyz, density), light);
    applyLayer(state, scatter, times(settings(c.desc, 60u).xyz, density));

    gain = settings(c.desc, 43u).xyz;
    color0 = lobeColor(c, lobe0, gain, false);
    color1 = lobeColor(c, lobe1, gain, true);
    float phase = max(0.1f, product(0.0795774683f, base));
    light = mad(strength0, multiply(incident0, phase + color0), ambient);
    light = mad(strength1, multiply(incident1, phase + color1), light);
    float2 power = settings(c.desc, 77u).zw;
    float amount = product(power.x, exp2(product(power.y, log2(1.0f - horizon))));
    scatter = multiply(settings(c.desc, 55u).xyz, times(light, amount));
    applyLayer(state, scatter, times(settings(c.desc, 61u).xyz, amount));
    return state;
}

float3 waterIrradiance(Pixel c, uint2 fog, float3 world)
{
    float3 transform = fields(fog, 1996u);
    float2 uv = mad(transform.z, world.xy, transform.xy);
    Texture2DArray<float4> probes = ResourceDescriptorHeap[slot(c.a, 36u)];
    float4 q0 = probes.SampleLevel(s2, float3(uv, 0.0f), 0.0f);
    float4 q2 = probes.SampleLevel(s2, float3(uv, 2.0f), 0.0f);
    float4 q1 = probes.SampleLevel(s2, float3(uv, 1.0f), 0.0f);
    float4 q4 = probes.SampleLevel(s2, float3(uv, 4.0f), 0.0f);
    float4 q3 = probes.SampleLevel(s2, float3(uv, 3.0f), 0.0f);
    float4 q5 = probes.SampleLevel(s2, float3(uv, 5.0f), 0.0f);
    float3 q6 = probes.SampleLevel(s2, float3(uv, 6.0f), 0.0f).xyz;
    float3 axis = fields(fog, 236u);
    float3 xyz = times(axis, 1.02332771f);
    float x = product(0.858085215f, axis.x);
    float y = product(0.858085215f, axis.y);
    float z2 = mad(axis.z * axis.z, 0.743124902f, -0.247708291f);
    float xy = product(0.429042608f, mad(axis.x, axis.x, -(axis.y * axis.y)));
    float3 sh = times(q0.xyz, 0.886227548f);
    sh = mad(xyz.z, q2.xyz, sh);
    sh = mad(xyz.y, q1.xyz, sh);
    sh = mad(xyz.x, float3(q0.w, q1.w, q2.w), sh);
    sh = mad(product(axis.z, y), q4.xyz, sh);
    sh = mad(product(axis.z, x), q3.xyz, sh);
    sh = mad(product(axis.x, y), q5.xyz, sh);
    sh = mad(z2, q6, sh);
    return mad(xy, float3(q3.w, q4.w, q5.w), sh);
}

float masking(float v)
{
    if (v < 1.6f)
    {
        float den = mad(mad(v, 0.598172009f, 0.81299299f), v, 1.46522999f);
        float num = mad(mad(v, 0.160631999f, -0.502758026f), v, 0.413332999f);
        return product(num, 1.0f / product(den, v));
    }
    return 0.0f;
}

float highlight(float grazing, float roughness, float adjust, float3 light, float3 h)
{
    float normalLight = saturate(-light.z);
    float normalHalf = saturate(h.z);
    float r = max(0.001f, roughness * roughness);
    float g2 = grazing * grazing;
    float shadow = sqrt(mad(g2, mad(-r, r, 1.0f), r * r));
    if (adjust > 0.0f)
    {
        float modified = mad(adjust, 1.0f - roughness, roughness);
        r = max(0.01f, modified * modified);
        shadow = masking(product(grazing, product(rsqrt(1.0f - g2), 1.0f / r)));
    }
    float invR2 = 1.0f / max(0.0001f, r * r);
    float invH2 = 1.0f / max(0.0001f, normalHalf * normalHalf);
    float cone = product(normalLight, product(rsqrt(mad(-normalLight, normalLight, 1.0f)), 1.0f / r));
    float visibility = 1.0f + shadow + masking(cone);
    float denom = product(product(product(4.0f, grazing), normalLight), visibility);
    float distribution = exp2(product(1.44269502f, mad(invR2, -invH2, invR2)));
    float lobe = product(invH2 * invH2, product(product(INV_PI, normalLight), invR2));
    return product(product(lobe, distribution), 1.0f / max(0.0001f, denom));
}

struct WaterLight
{
    float3 reflection, diffuse;
};

float projected(float4 row, float3 pos)
{
    return row.w + mad(row.z, pos.z, mad(row.y, pos.y, product(row.x, pos.x)));
}

WaterLight waterLight(Pixel c, float3 world, float height, float grazing, float roughness, float exposure)
{
    uint shadow = entry(c.b, 26u);
    float2 uv = float2(projected(settings(shadow, 33u), world), projected(settings(shadow, 34u), world));
    float z = projected(settings(shadow, 35u), world);
    float2 distance = abs(mad(uv, 2.0f, -1.0f));
    float edge = 1.0f;
    float3 map = 0.0f;
    if (!any(distance > 1.0f))
    {
        edge = saturate(product(10.0f, max(distance.x, distance.y) - 0.9f));
        Texture2D<float4> shadows = ResourceDescriptorHeap[slot(c.a, 64u)];
        map = shadows.SampleLevel(s2, uv, 1.0f).xyz;
    }
    uint2 fog = rawView(c.a, 8u);
    float occlusion = min(map.z, max(0.0f, mad(map.y, z, -map.x)));
    float lit = saturate(exp2(product(-1.44269502f, occlusion)) + field(fog, 584u));
    float sun = mad(field(fog, 580u) - lit, edge, lit);
    WaterLight result = (WaterLight)0;
    if (sun > 0.0f)
    {
        float3 probe = max(0.0f, times(waterIrradiance(c, fog, world), exposure));
        float3 profile = sampleProfile(c, height);
        float3 irradiance = times(times(probe, field(fog, 272u)), 1.0f / max(0.001f, sun));
        uint2 light = rawView(c.b, 0u);
        float3 color = times(fields(light, 300u), field(rawView(c.a, 11u), 84u));
        float3 delta = mad(-color, profile, irradiance);
        float blend = product(field(fog, 276u), 1.0f - sun);
        float3 value = times(mad(blend, delta, multiply(color, profile)), sun);
        float adjustment = field(fog, 268u);
        adjustment = mad(field(fog, 264u) - adjustment, sun, adjustment);
        float3 axis = fields(light, 272u);
        float3 h = unitDirection(-c.direction - axis);
        float cosine = saturate(mad(-axis.z, h.z, mad(-axis.x, h.x, -product(axis.y, h.y))));
        float f = 1.0f - cosine;
        float sq = f * f;
        float fresnel = mad(product(sq * sq, f), 0.98f, 0.02f);
        float spec = highlight(grazing, roughness, adjustment, axis, h);
        result.reflection = times(times(value, fresnel), spec);
        result.diffuse = times(value, 0.0795774683f);
    }
    return result;
}

float2 terrainUV(float2 offset, float4 region)
{
    float2 d = offset - region.xy;
    return float2(product(d.x, 1.0f / region.z), mad(-d.y, 1.0f / region.w, 1.0f));
}

float3 waterScatter(Pixel c, float2 offset, float3 light)
{
    float4 low = settings(c.desc, 115u);
    float3 high = settings(c.desc, 116u).xyz;
    uint flags = asuint(low.w);
    float3 scatter = low.xyz;
    float3 absorption = high;
    if ((flags & 8u) != 0u)
    {
        uint terrain = entry(c.a, 103u);
        float4 outer = settings(terrain, 0u);
        float4 innerRegion = settings(terrain, 1u);
        float2 nearUV = terrainUV(offset, innerRegion);
        float2 farUV = terrainUV(offset, outer);
        Texture2D<float4> nearScatter = ResourceDescriptorHeap[slot(c.a, 63u)];
        Texture2D<float4> farScatter = ResourceDescriptorHeap[slot(c.a, 27u)];
        Texture2D<float4> nearAbsorption = ResourceDescriptorHeap[slot(c.a, 93u)];
        Texture2D<float4> farAbsorption = ResourceDescriptorHeap[slot(c.a, 21u)];
        float4 a = nearScatter.SampleLevel(s2, nearUV, 0.0f);
        float4 b = farScatter.SampleLevel(s2, farUV, 0.0f);
        float4 d = nearAbsorption.SampleLevel(s2, nearUV, 0.0f);
        float4 e = farAbsorption.SampleLevel(s2, farUV, 0.0f);
        float2 center = abs(mad(innerRegion.zw, -0.5f, offset) - innerRegion.xy);
        float edgeX = saturate(product(center.x, 1.0f / product(innerRegion.z, 0.5f)));
        float edgeY = saturate(product(center.y, 1.0f / product(innerRegion.w, 0.5f)));
        float t = saturate(product(5.00000048f, max(edgeX, edgeY) - 0.8f));
        float weight = product(t * t, t * -2.0f + 3.0f);
        float4 s = mad(weight, b - a, a);
        float4 k = mad(weight, e - d, d);
        scatter = times(s.xyz, s.w);
        absorption = times(k.xyz, k.w);
        if ((flags & 32u) != 0u)
        {
            scatter = multiply(low.xyz, scatter);
            absorption = multiply(high, absorption);
        }
    }
    if ((flags & 16u) != 0u)
    {
        float4 tint = settings(c.desc, 112u);
        scatter = mad(tint.w, tint.xyz - scatter, scatter);
        absorption = mad(tint.w, settings(c.desc, 113u).xyz - absorption, absorption);
    }
    float3 k = max(absorption, scatter);
    float3 transmission = 1.0f - exp2(times(k, -1442.69507f));
    // The red channel applies transmission before lighting.
    float3 reflected = mad(0.0795774683f, fields(rawView(c.a, 11u), 72u), light);
    float r = product(product(transmission.x, scatter.x), reflected.x);
    float g = product(product(reflected.y, scatter.y), transmission.y);
    float b = product(product(reflected.z, scatter.z), transmission.z);
    return multiply(float3(r, g, b), 1.0f / max(1e-6f, k));
}

float positiveInf(float v)
{
    return select((asuint(v) & 0x7fffffffu) == 0x7f800000u, abs(v), v);
}

Pair water(Pixel c, Pair state)
{
    float3 world = times(c.ray, c.depth);
    float3 origin = settings(entry(c.b, 27u), 12u).xyz;
    float2 offset = mad(c.ray.xy, c.depth, -origin.xy);
    float grazing = median3(-c.direction.z, 0.0001f, 1.0f);
    float roughness = settings(c.desc, 146u).w;
    float exposure = field(rawView(c.a, 6u), 8u);
    WaterLight light = waterLight(c, world, world.z - origin.z, grazing, roughness, exposure);
    Texture2D<float4> brdf = ResourceDescriptorHeap[slot(c.a, 51u)];
    float2 terms = brdf.SampleLevel(s3, float2(grazing, roughness), 0.0f).xy;
    float inv = rsqrt(lengthSquared(float3(c.direction.xy, abs(c.direction.z))));
    float scale = product(inv, 1.0f / mad(abs(c.direction.z), inv, 1.0f));
    float2 uv = mad(times(c.direction, scale).xy, 0.5f, 0.5f);
    Texture2D<float4> sky = ResourceDescriptorHeap[slot(c.a, 39u)];
    float3 reflection = mad(exposure, sky.SampleLevel(s1, uv, 0.0f).xyz, light.reflection);
    float fresnel = mad(0.98f, terms.x, product(0.02f, terms.y));
    float3 scatter = waterScatter(c, offset, light.diffuse);
    float inverse = 1.0f / c.farDepth;
    float fade = saturate(product(positiveInf(inverse), c.depth));
    float ramp = saturate(product(positiveInf(inverse + inverse), mad(-0.5f, c.farDepth, c.depth)));
    float3 value = times(reflection, product(fresnel, fade));
    value = mad(product(1.0f - fresnel, ramp), scatter, value);
    float2 extent = settings(c.desc, 161u).xy;
    float opacity = max(0.05f, saturate(mad(c.depth, extent.x, extent.y)));
    state.light = mad(multiply(value, state.scatter), opacity, state.light);
    state.scatter = 0.0f;
    return state;
}

void writeOutput(uint table, uint index, uint2 xy, float4 value)
{
    globallycoherent RWTexture2D<float4> target = ResourceDescriptorHeap[slot(table, index)];
    target[xy] = value;
}

[numthreads(8, 8, 1)]
void main(uint3 gid : SV_GroupID, uint3 tid : SV_GroupThreadID)
{
    Pixel c;
    c.a = ud[1].x;
    c.b = ud[1].y;
    c.desc = entry(c.a, 101u);
    c.size = settings(c.desc, 27u);
    c.halfSize = settings(c.desc, 28u).zw;
    uint2 grid = asuint(settings(c.desc, 185u).xy);
    uint group = gid.x + ud[1].w + grid.x * grid.y;
    Buffer<float4> tiles = ResourceDescriptorHeap[slot(c.b, 1u)];
    uint word = WaveReadLaneFirst(asuint(tiles[min(group, BUF_MAX_INDEX)].x));
    uint2 tile = uint2(word >> 16u, word & 65535u);
    uint2 raw = tile * 8u + tid.xy;
    uint2 halfPixel = raw >> 1u;
    uint phase = ((raw.y & 1u) << 1u) | (raw.x & 1u);
    Texture2D<float4> ids = ResourceDescriptorHeap[slot(c.b, 10u)];
    uint selected = uint(ids.Load(int3(halfPixel, 0)).x);
    bool center = phase == selected;
    c.xy = halfPixel * 2u + subsample(phase);
    Texture2D<float4> depths = ResourceDescriptorHeap[slot(c.b, 15u)];
    c.depth = depths.Load(int3(c.xy, 0)).x;
    float2 pos = float2(int2(c.xy)) + 0.5f;
    c.uv = float2(product(c.size.x, pos.x), product(c.size.y, pos.y));
    float2 ndc = mad(c.uv, float2(2.0f, -2.0f), float2(-1.0f, 1.0f));
    uint2 camera = rawView(c.b, 2u);
    float3 x = fields(camera, 16u);
    float3 y = fields(camera, 28u);
    float3 z = fields(camera, 40u);
    c.ray = float3(mad(x.x, ndc.x, mad(ndc.y, x.y, x.z)),
                   mad(y.x, ndc.x, mad(ndc.y, y.y, y.z)),
                   mad(z.x, ndc.x, mad(ndc.y, z.y, z.z)));
    c.direction = unitDirection(c.ray);
    c.farDepth = field(camera, 56u);

    loadTile(c, tile, tid.xy, ids);
    Neighbours n = collect(c, halfPixel, tid.xy, center);
    float age = reproject(c, n, center);
    Pair result = n.current;
    if (any(result.scatter > 0.0f) && c.farDepth < c.depth)
    {
        float4 distance = settings(c.desc, 145u);
        if (c.depth == distance.w + distance.w)
            result = atmosphere(c, result, distance);
        else
            result = water(c, result);
    }

    float scale = field(rawView(c.a, 6u), 4u);
    float3 history = times(n.current.light, scale);
    float3 output = times(result.light, scale);
    if ((asuint(settings(c.desc, 150u).w) & 32u) != 0u)
    {
        writeOutput(c.b, 24u, c.xy, asfloat(pack_rgb9e5(bound3(history, 0.0f, 65408.0f))));
        writeOutput(c.b, 22u, c.xy, asfloat(pack_rgb9e5(bound3(output, 0.0f, 65408.0f))));
        writeOutput(c.b, 18u, c.xy, 0.0f);
    }
    else
    {
        writeOutput(c.b, 23u, c.xy, float4(history, 0.0f));
        writeOutput(c.b, 19u, c.xy, float4(output, 0.0f));
        writeOutput(c.b, 21u, c.xy, 0.0f);
    }
    writeOutput(c.b, 17u, c.xy, float4(n.current.scatter, age));
    writeOutput(c.b, 25u, c.xy, float4(result.scatter, age));
    writeOutput(c.b, 20u, c.xy, 1.0f);
}
