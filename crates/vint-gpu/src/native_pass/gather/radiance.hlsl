// SPDX-License-Identifier: GPL-3.0-or-later
// Probe radiance filtering. Each 8x8 group owns one probe. Reconstruct
// its direction once, then project that direction into the previous
// frame and the neighbouring probes in this frame.
#include "common.hlsl"

float product(float a, float b)
{
    return ((a == 0.0f) | (b == 0.0f)) ? 0.0f : a * b;
}

float3 product3(float3 a, float b)
{
    return float3(product(a.x, b), product(a.y, b), product(a.z, b));
}

float luminance(float3 rgb)
{
    return mad(0.0720999986f, rgb.z, mad(0.212500006f, rgb.x, product(0.715399981f, rgb.y)));
}

float lengthSquared(float3 v)
{
    return mad(v.z, v.z, mad(v.x, v.x, v.y * v.y));
}

float inner(float3 a, float3 b)
{
    return mad(a.z, b.z, mad(a.x, b.x, product(a.y, b.y)));
}

float3 unitDirection(float3 v)
{
    return product3(v, rsqrt(lengthSquared(v)));
}

uint2 rawView(uint table, uint index)
{
    uint d = entry(table, index);
    uint resource = select((d >> 31u) != 0u, 606783u, min(d, NULL_VIEW_SLOT));
    return uint2(resource, WaveReadLaneFirst(bias(d)));
}

uint word(uint2 view, uint off)
{
    ByteAddressBuffer data = ResourceDescriptorHeap[view.x];
    return WaveReadLaneFirst(data.Load(raw_off(view.y, off)));
}

float3 triple(uint2 view, uint off)
{
    return asfloat(uint3(word(view, off), word(view, off + 4u), word(view, off + 8u)));
}

float4 settings(uint desc, uint row)
{
    bool sharedView = (desc >> 31u) != 0u;
    uint index = select(sharedView, 606783u, min(desc, NULL_VIEW_SLOT));
    ByteAddressBuffer data = ResourceDescriptorHeap[index];
    uint base = select(sharedView, desc << 4u, 0u);
    return asfloat(WaveReadLaneFirst(data.Load4(min(base + row * 16u, RAW_MAX_OFFSET))));
}

uint packedValue(uint table, uint index, uint probe)
{
    Buffer<float4> data = ResourceDescriptorHeap[slot(table, index)];
    return WaveReadLaneFirst(asuint(data[min(probe, BUF_MAX_INDEX)].x));
}

struct Probe
{
    uint position;
    float depth;
    uint normal;
};

Probe getProbe(uint2 data, uint index)
{
    uint offset = index * 12u;
    Probe p;
    p.position = word(data, offset);
    p.depth = asfloat(word(data, offset + 4u));
    p.normal = word(data, offset + 8u);
    return p;
}

uint2 pixelOf(Probe p)
{
    return uint2(p.position & 8191u, (p.position >> 13u) & 8191u);
}

uint2 tileOf(uint index)
{
    return uint2((index << 3u) & 2040u, (index >> 5u) & 134217720u);
}

struct Camera
{
    float3 x, y, z;
};

float3 cameraRay(Camera c, float2 uv)
{
    float x = mad(uv.x, 2.0f, -1.0f);
    float y = mad(uv.y, -2.0f, 1.0f);
    return float3(mad(c.x.x, x, mad(c.x.y, y, c.x.z)),
                  mad(c.y.x, x, mad(c.y.y, y, c.y.z)),
                  mad(c.z.x, x, mad(c.z.y, y, c.z.z)));
}

struct Basis
{
    float3 n;
    float3 u;
    float3 v;
};

Basis frameOf(uint packed)
{
    float3 d = mad(0.00784313772f, float3(packed & 255u, (packed >> 8u) & 255u,
                                           (packed >> 16u) & 255u), -1.0f);
    float inv = rsqrt(lengthSquared(d));
    float3 n = product3(d, inv);
    float s = n.z >= 0.0f ? 1.0f : -1.0f;
    float k = 1.0f / mad(d.z, inv, s);
    float sx = product(s, n.x);
    float yk = product(n.y, k);
    float xy = product(n.x, yk);
    Basis b;
    b.n = n;
    b.u = float3(mad(product(n.x, k), sx, -1.0f), product(s, xy), sx);
    b.v = float3(xy, mad(yk, n.y, -s), n.y);
    return b;
}

float signedMagnitude(float x, float signValue)
{
    return signValue < 0.0f ? -abs(x) : abs(x);
}

float3 probeRay(Basis b, uint2 local)
{
    float2 p = mad(float2(local) + 0.5f, 0.25f, -1.0f);
    float u = (p.x + p.y) * 0.5f;
    float v = (p.x - p.y) * 0.5f;
    float z = (1.0f - abs(u)) - abs(v);
    float r = 1.0f - abs(z);
    float angle = select(r == 0.0f, 0.0f,
        product(0.785398185f, mad(abs(v) - abs(u), 1.0f / r, 1.0f)));
    float turns = mad(angle, 0.159154937f, -trunc(product(angle, 0.159154937f)));
    float phase = select(turns == 0.0f, turns, turns - round(turns));
    float a = phase * 6.28318548f;
    float c = select(abs(phase) == 0.25f, 0.0f, cos(a));
    float s = select(abs(phase) == 0.5f, 0.0f, sin(a));
    float magnitude = product(sqrt(mad(-r, r, 2.0f)), r);
    float x = product(signedMagnitude(c, u), magnitude);
    float y = product(signedMagnitude(s, v), magnitude);
    float h = signedMagnitude(mad(-r, r, 1.0f), z);
    return mad(b.n, h, mad(b.v, y, product3(b.u, x)));
}

// Equal-area projection. Keep the two different polynomial endpoints
// and the signed zeros before transforming to atlas coordinates.
float2 project(Basis b, float3 direction, out float facing)
{
    float x = mad(b.u.z, direction.z, mad(b.u.y, direction.y, product(b.u.x, direction.x)));
    float y = mad(b.v.z, direction.z, mad(b.v.y, direction.y, product(b.v.x, direction.x)));
    float z = mad(b.n.z, direction.z, mad(b.n.y, direction.y, product(b.n.x, direction.x)));
    facing = z > 0.0f ? 1.0f : 0.0f;
    float q = product(min(abs(x), abs(y)), 1.0f / (5.42101086e-20f + max(abs(x), abs(y))));
    float p = mad(q, -0.0251390971f, 0.0419038832f);
    p = mad(p, q, 0.088177070f);
    p = mad(p, q, -0.247333735f);
    p = mad(p, q, 0.00615720171f);
    p = mad(p, q, 0.636226535f);
    float t = select(abs(x) < abs(y), mad(-p, q, 0.999995947f), mad(p, q, 0.00000406758545f));
    float r = sqrt(1.0f - abs(z));
    float hi = mad(-t, r, r);
    float2 uv = select(z < 0.0f, float2(mad(-t, r, 1.0f), 1.0f - hi), float2(hi, product(t, r)));
    uv = asfloat(asuint(uv) ^ (asuint(float2(x, y)) & 0x80000000u));
    return mad(float2(uv.x + uv.y, uv.x - uv.y), 4.0f, 4.0f);
}

// Match the guest quotient estimate, including both remainder corrections
// and a zero divisor. Both pixel coordinates share the reciprocal.
uint2 gridCell(uint2 pixel, uint size)
{
    uint a = uint(product(4294966784.0f, 1.0f / float(size)));
    uint b = a + uint((uint64_t(a) * uint64_t((0u - size) * a)) >> 32u);
    uint2 q = uint2(uint((uint64_t(pixel.x) * b) >> 32u), uint((uint64_t(pixel.y) * b) >> 32u));
    uint2 remainder = pixel - q * size;
    q += select(remainder >= size, 1u, 0u);
    remainder = select(remainder >= size, remainder - size, remainder);
    return q + select(remainder >= size, 1u, 0u);
}

// The history age is rounded after a corrected reciprocal. One ULP here
// can change the integer age and the next frame's filter radius.
float ageReciprocal(float weight)
{
    float inv = 1.0f / weight;
    uint w = asuint(weight);
    uint exponent = (w >> 23u) & 255u;
    if (exponent - 1u > 250u)
        return inv;
    uint mantissa = (w & 0x7fffffu) | 0x800000u;
    int errorBits = asint(mantissa * ((asuint(inv) & 0x7fffffu) | 0x800000u));
    float factor = abs(inv) * asfloat(w & 0x7f800000u) * 1.192092896e-7f;
    uint adjusted = asuint(inv) - asuint(int(round(float(errorBits) * factor)));
    int diff = asint((mantissa * ((adjusted & 0x7fffffu) | 0x800000u)) << 1u);
    adjusted -= diff > int(mantissa) ? 1u : 0u;
    adjusted += diff < -int(mantissa) ? 1u : 0u;
    return asfloat(adjusted);
}

struct History
{
    float3 radiance;
    float weight;
    float3 diffuse;
    float diffuseWeight;
    float depthWeight;
    float count;
    uint age;
    float ageWeight;
};

struct Context
{
    uint a, b, desc, index;
    uint2 probes;
    uint2 dimensions;
    float2 screen;
    float2 uv;
    Probe center;
    float3 n;
    float3 position;
    float3 ray;
    float distance;
    Camera camera;
    uint layers;
    float gain;
    float scale;
};

History gatherHistory(Context c, int2 firstCell)
{
    History h = (History)0;
    if (int(c.layers) <= 0)
        return h;

    uint2 records = rawView(c.b, 4u);
    Texture2D<float4> previous = ResourceDescriptorHeap[slot(c.b, 7u)];
    Texture2D<float4> previousDistance = ResourceDescriptorHeap[slot(c.b, 9u)];
    Camera old;
    old.x = settings(c.desc, 21u).xyz;
    old.y = settings(c.desc, 22u).xyz;
    old.z = settings(c.desc, 23u).xyz;
    float depthOffset = settings(c.desc, 16u).w;
    float threshold = settings(c.desc, 7u).x;
    float slope = 1.0f / (1.0f - threshold);
    if ((asuint(slope) & 0x7fffffffu) == 0x7f800000u)
        slope = abs(slope);
    float invDepth = 1.0f / max(0.00001f, c.center.depth);
    float ageSum = 0.0f;
    uint step = c.dimensions.x * c.dimensions.y;

    [loop] for (int dx = 0; dx < 2; ++dx)
    [loop] for (int dy = 0; dy < 2; ++dy)
    {
        uint2 cell = asuint(firstCell + int2(dx, dy));
        if (any(int2(cell) < 0) || any(cell >= c.dimensions))
            continue;
        uint base = cell.y * c.dimensions.x + cell.x;
        [loop] for (uint layer = 0; layer < min(c.layers, 4096u); ++layer)
        {
            uint index = base + step * layer;
            Probe p = getProbe(records, index);
            if (p.depth < 0.0f)
                break;
            Basis b = frameOf(p.normal);
            float2 pixel = float2(pixelOf(p)) + 0.5f;
            float2 offset = mad(c.screen, -pixel, c.uv);
            float2 delta = float2(product(float(c.dimensions.x), offset.x),
                                  product(float(c.dimensions.y), offset.y));
            float radius = mad(delta.x, delta.x, delta.y * delta.y);
            float adjusted = p.depth + depthOffset;
            float mismatch = min(product(abs(p.depth - c.center.depth), invDepth),
                                 product(abs(adjusted - c.center.depth), invDepth));
            float wd = saturate(product(-mismatch, 4.0f) + 1.0f);
            float w = product(1.0f / mad(0.25f, radius, 1.0f), wd);
            float wn = max(0.0f, inner(c.n, b.n));
            h.depthWeight += wd;
            h.count = mad(float(packedValue(c.b, 2u, index)), wd, h.count);
            if (layer == 0u && (p.position & 0x04000000u) != 0u)
            {
                uint rgb = packedValue(c.b, 0u, index);
                float scale = exp2(float(int(rgb >> 27u) - 24));
                float3 channels = float3(rgb & 511u, (rgb >> 9u) & 511u, (rgb >> 18u) & 511u);
                h.diffuse = mad(product(scale, product(w, wn)), channels, h.diffuse);
                h.diffuseWeight = mad(w, wn, h.diffuseWeight);
            }
            h.ageWeight = mad(wn, wd, h.ageWeight);
            ageSum = mad(float(packedValue(c.b, 1u, index)), product(wn, wd), ageSum);

            float facing;
            float2 address = project(b, c.ray, facing);
            uint2 at = tileOf(index) | min(uint2(address), 7u);
            float distance = min(c.distance, previousDistance.Load(int3(at, 0)).x);
            float2 uv = float2(product(c.screen.x, pixel.x), product(c.screen.y, pixel.y));
            float3 origin = mad(cameraRay(old, uv), adjusted, -c.position);
            float3 dir = unitDirection(mad(distance, c.ray, origin));
            float agreement = saturate(product(slope, inner(dir, c.ray) - threshold));
            float weight = product(w, agreement);
            h.weight = mad(weight, facing, h.weight);
            h.radiance = mad(product(weight, facing), previous.Load(int3(at, 0)).xyz, h.radiance);
            if ((p.position & 0x80000000u) == 0u)
                break;
        }
    }
    if (h.weight > 0.0f)
    {
        float exposure = asfloat(word(rawView(c.a, 38u), 0u));
        h.radiance = product3(product3(h.radiance, 1.0f / h.weight), exposure);
    }
    h.age = h.ageWeight > 0.0f ? uint(mad(ageSum, ageReciprocal(h.ageWeight), 0.5f)) : 0u;
    if (!(h.diffuseWeight <= 0.0f))
    {
        float exposure = asfloat(word(rawView(c.a, 38u), 0u));
        h.diffuse = product3(product3(h.diffuse, 1.0f / h.diffuseWeight), exposure);
        h.diffuseWeight = 1.0f;
    }
    if (h.depthWeight > 0.0f)
        h.count = product(h.count, 1.0f / h.depthWeight);
    return h;
}

// The hardware median instruction chooses the smaller numeric input
// when one of its three operands is NaN.
float3 median3(float3 v, float3 lo, float3 hi)
{
    float3 a = min(v, lo);
    float3 m = max(a, min(max(v, lo), hi));
    bool3 nan = (asuint(abs(v)) > 0x7f800000u) | (asuint(abs(lo)) > 0x7f800000u)
              | (asuint(abs(hi)) > 0x7f800000u);
    return select(nan, min(a, hi), m);
}

struct Moments
{
    float3 sum;
    float3 square;
    float weight;
};

struct Filter
{
    Moments radiance;
    Moments diffuse;
    float3 color;
    float3 indirect;
    float weight;
};

float compressWeight(float3 rgb, float gain)
{
    return 1.0f / mad(luminance(rgb), gain, 1.0f);
}

Filter gatherCurrent(Context c, uint2 grid, uint2 cell, float3 sampleRGB, uint age)
{
    Filter f = (Filter)0;
    float3 center = product3(sampleRGB, c.scale);
    f.radiance.weight = 1.0f;
    f.radiance.sum = center;
    f.radiance.square = center * center;
    f.weight = compressWeight(center, c.gain);
    f.color = product3(center, f.weight);

    uint stride = c.dimensions.x * c.dimensions.y;
    int radius = c.index >= stride ? 1 : 2;
    float2 falloff = float2(c.dimensions) * (age == 0u ? 0.0625f : 0.5f);
    float invDepth = 1.0f / max(0.00001f, c.center.depth);
    uint flags = c.center.position >> 26u;
    bool moreLayers = (flags & 32u) != 0u;
    float2 atlasScale = asfloat(uint2(word(grid, 1812u), word(grid, 1816u)));
    Texture2D<float4> radiance = ResourceDescriptorHeap[slot(c.b, 8u)];
    Texture2D<float4> distances = ResourceDescriptorHeap[slot(c.b, 6u)];

    [loop] for (int dx = -radius; dx <= radius; ++dx)
    [loop] for (int dy = -radius; dy <= radius; ++dy)
    {
        uint2 other = cell + uint2(dx, dy);
        if (any(int2(other) < 0) || any(other >= c.dimensions))
            continue;
        uint start = other.y * c.dimensions.x + other.x;
        uint count = (dx | dy) == 0 && moreLayers ? 4096u : 1u;
        [loop] for (uint layer = 0; layer < min(count, c.layers); ++layer)
        {
            uint index = start + stride * layer;
            Probe p = getProbe(c.probes, index);
            if (p.depth < 0.0f)
                break;

            Basis b = frameOf(p.normal);
            float mismatch = product(abs(p.depth - c.center.depth), invDepth);
            float wd = saturate(product(-mismatch, 4.0f) + 1.0f);
            float2 pixel = float2(pixelOf(p)) + 0.5f;
            float2 offset = mad(pixel, c.screen, -c.uv);
            float2 delta = float2(product(falloff.x, offset.x), product(falloff.y, offset.y));
            float weight = product(wd, 1.0f / mad(delta.x, delta.x, mad(delta.y, delta.y, 1.0f)));

            if (layer == 0u && (flags & 1u) != 0u && (p.position & 0x04000000u) != 0u)
            {
                float3 rgb = product3(unpack_rgb9e5(packedValue(c.b, 5u, index)), c.scale);
                float3 color = product3(rgb, compressWeight(rgb, c.gain));
                float cosine = saturate(inner(b.n, c.n));
                float w = product(weight, cosine);
                f.diffuse.weight = mad(weight, cosine, f.diffuse.weight);
                f.diffuse.sum = mad(w, color, f.diffuse.sum);
                f.diffuse.square = mad(w, color * color, f.diffuse.square);
            }
            if (index == c.index)
                continue;
            float facing;
            float2 address = project(b, c.ray, facing);
            uint2 tile = tileOf(index);
            uint2 at = tile + uint2(min(7.0f, address));
            float2 texel = float2(tile) + median3(float3(address, 0.0f), 0.5f, 7.5f).xy;
            float2 uv = float2(product(atlasScale.x, texel.x), product(atlasScale.y, texel.y));
            float3 rgb = product3(radiance.SampleLevel(s0, uv, 0.0f).xyz, c.scale);
            float distance = min(c.distance, distances.Load(int3(at, 0)).x);
            float2 screen = float2(product(c.screen.x, pixel.x), product(c.screen.y, pixel.y));
            float3 pos = product3(cameraRay(c.camera, screen), p.depth);
            float3 direction = unitDirection(mad(distance, c.ray, pos - c.position));
            float agreement = saturate(product(19.9999962f, inner(direction, c.ray) - 0.949999988f));
            float w = product(product(weight, agreement), facing);
            float compress = compressWeight(rgb, c.gain);
            f.weight = mad(w, compress, f.weight);
            f.color = mad(product(w, compress), rgb, f.color);
            float support = product(wd, facing);
            f.radiance.weight = mad(wd, facing, f.radiance.weight);
            f.radiance.sum = mad(support, rgb, f.radiance.sum);
            f.radiance.square = mad(rgb * rgb, support, f.radiance.square);
        }
    }
    if (f.weight > 0.0f)
        f.color = product3(f.color, 1.0f / f.weight);
    f.indirect = f.diffuse.sum;
    if (f.diffuse.weight > 0.0f)
        f.indirect = product3(f.indirect, 1.0f / f.diffuse.weight);
    return f;
}

groupshared float3 samples[64];
groupshared uint clipped;

// Keep the original x-major accumulation and exclusion of tile coordinate
// (0,0). Every raw RGB triple was already read by its owning lane. Reuse
// those triples across the existing group barrier before scaling.
void addLocalMoments(inout Moments m, uint2 local, float scale)
{
    [unroll] for (int dx = -1; dx <= 1; ++dx)
    [unroll] for (int dy = -1; dy <= 1; ++dy)
    {
        uint2 p = local + uint2(dx, dy);
        if (all(p < 8u) && any(p != 0u))
        {
            float3 rgb = samples[p.y * 8u + p.x];
            float3 scaled = product3(rgb, scale);
            m.weight += 1.0f;
            m.sum = mad(scale, rgb, m.sum);
            m.square = mad(scaled, scaled, m.square);
        }
    }
}

float curve(float v)
{
    return select(v > 1.0f, sqrt(v), v);
}

float3 curve3(float3 v)
{
    return select(v > 1.0f, sqrt(v), v);
}

float3 blendHistory(Moments m, float3 current, float3 prior, float3 limits,
                    float exposure, float alpha, out bool clip)
{
    float inv = 1.0f / m.weight;
    float3 mean = product3(m.sum, inv);
    float3 square = product3(m.square, inv);
    float3 sigma = sqrt(abs(mad(-mean, mean, square)));
    float scale = mad(limits.x, exposure, limits.y);
    float previous = curve(luminance(product3(prior, scale)));
    float center = curve(luminance(product3(mean, scale)));
    float deviation = curve(max(0.01f, luminance(product3(sigma, scale))));
    // saturate(infinity * x), with the original zero-preserving product.
    clip = mad(-limits.z, deviation, abs(previous - center)) > 0.0f;
    float3 bounded = median3(prior, mad(m.sum, inv, -sigma), mad(m.sum, inv, sigma));
    float3 adjusted = mad(clip ? 1.0f : 0.0f, bounded - prior, prior);
    float3 a = curve3(current);
    float3 b = curve3(adjusted);
    float3 result = mad(b - a, alpha, a);
    return select(result > 1.0f, result * result, result);
}

// The diffuse moments use distinct divisors for the first and second
// moments. Retain them even when the support of one is empty.
float3 blendDiffuse(Filter f, History h, float gain, float rejection, float alpha, float power)
{
    if (h.diffuseWeight <= 0.0f)
        return f.indirect;
    float inv = 1.0f / f.radiance.weight;
    float3 mean = product3(f.diffuse.sum, inv);
    float3 square = product3(f.diffuse.square, 1.0f / f.diffuse.weight);
    float3 sigma = sqrt(abs(mad(-mean, mean, square)));
    float3 prev = product3(h.diffuse, compressWeight(h.diffuse, gain));
    float3 bounded = median3(prev, mad(f.diffuse.sum, inv, -sigma), mad(f.diffuse.sum, inv, sigma));
    float weight = product(exp2(product(power, log2(1.0f - rejection))), alpha);
    float3 color = mad(weight, bounded - f.indirect, f.indirect);
    return product3(color, 1.0f / mad(-luminance(color), gain, 1.0f));
}

void storeProbe(Context c, Filter f, History h, float outputScale, float alpha, uint age)
{
    float rejection = 0.0f;
    if (clipped != 0u)
    {
        float count = product(0.000488519785f, float(clipped));
        float total = product(0.000488519785f, float(64u * 2047u));
        float ratio = saturate(product(settings(c.desc, 29u).y, product(count, 1.0f / total)));
        rejection = exp2(product(0.150000006f, log2(saturate(product(1.11111116f, ratio - 0.1f)))));
    }

    uint index = min(c.index, BUF_MAX_INDEX);
    globallycoherent RWBuffer<float4> state = ResourceDescriptorHeap[slot(c.b, 10u)];
    float change = 0.0f;
    uint flags = c.center.normal >> 24u;
    if ((flags & 3u) != 1u && (flags & 7u) != 2u && h.depthWeight > 0.0f)
    {
        uint current = asuint(state[index].x);
        state[BUF_MAX_INDEX] = 0.0f;
        float diff = product(0.00392156886f, abs(float(current) - h.count));
        change = saturate(product(settings(c.desc, 30u).y, diff));
    }
    float3 indirect = blendDiffuse(f, h, c.gain, rejection, alpha, settings(c.desc, 8u).x);
    uint rgb = pack_rgb9e5(product3(indirect, outputScale));
    int next = max(1, int(product(1.0f - max(rejection, change), float(int(age)))));
    uint mask = (uint(product(15.0f, change)) << 4u) | uint(product(15.0f, rejection));

    // Keep both typed read/zero-store pairs and the untouched components.
    float4 record = state[index];
    state[BUF_MAX_INDEX] = 0.0f;
    record.y = asfloat(mask);
    state[index] = record;
    globallycoherent RWBuffer<float4> diffuse = ResourceDescriptorHeap[slot(c.b, 11u)];
    globallycoherent RWBuffer<float4> ages = ResourceDescriptorHeap[slot(c.b, 12u)];
    diffuse[index] = float4(asfloat(rgb), 0.0f, 0.0f, 0.0f);
    ages[index] = asfloat(next);
}

[numthreads(8, 8, 1)]
void main(uint3 groupID : SV_GroupID, uint3 threadID : SV_GroupThreadID, uint lane : SV_GroupIndex)
{
    uint2 local = threadID.xy;
    Context c;
    c.a = ud[1].x;
    c.b = ud[1].y;
    c.index = groupID.x + ud[1].z;
    c.probes = rawView(c.a, 35u);
    c.center = getProbe(c.probes, c.index);
    // This branch is uniform over all 64 lanes of a probe.
    if (c.center.depth < 0.0f)
        return;

    uint2 camera = rawView(c.b, 3u);
    c.camera.x = triple(camera, 16u);
    c.camera.y = triple(camera, 28u);
    c.camera.z = triple(camera, 40u);
    c.screen = asfloat(uint2(word(camera, 76u), word(camera, 80u)));
    uint2 pixel = pixelOf(c.center);
    float2 screenPixel = float2(pixel) + 0.5f;
    c.uv = float2(product(c.screen.x, screenPixel.x), product(c.screen.y, screenPixel.y));
    c.position = product3(cameraRay(c.camera, c.uv), c.center.depth);
    Basis basis = frameOf(c.center.normal);
    c.n = basis.n;
    c.ray = probeRay(basis, local);

    uint2 grid = rawView(c.a, 28u);
    c.dimensions = uint2(word(grid, 1796u), word(grid, 1800u));
    uint size = word(grid, 1804u);
    c.desc = entry(c.b, 16u);
    c.layers = asuint(settings(c.desc, 31u).y);

    Texture2D<float4> flow = ResourceDescriptorHeap[slot(c.a, 65u)];
    Texture2D<float4> exposureMap = ResourceDescriptorHeap[slot(c.a, 80u)];
    Texture2D<float4> distances = ResourceDescriptorHeap[slot(c.b, 6u)];
    uint2 atlas = tileOf(c.index) + local;
    c.distance = distances.Load(int3(atlas, 0)).x;
    float exposure = WaveReadLaneFirst(exposureMap.Load(int3(0, 0, 0)).x);
    c.gain = product(settings(c.desc, 5u).y, exposure);
    float2 previousPixel = screenPixel + WaveReadLaneFirst(flow.Load(int3(pixel, 0)).xy);
    float2 uv = float2(product(c.screen.x, previousPixel.x), product(c.screen.y, previousPixel.y));
    int2 firstCell = int2(mad(float2(c.dimensions), uv, -0.5f));
    uint2 radianceScale = rawView(c.a, 23u);
    c.scale = asfloat(word(radianceScale, 0u));
    float outputScale = asfloat(word(radianceScale, 4u));
    History h = gatherHistory(c, firstCell);

    Texture2D<float4> current = ResourceDescriptorHeap[slot(c.b, 8u)];
    float3 raw = current.Load(int3(atlas, 0)).xyz;
    Filter f = gatherCurrent(c, grid, gridCell(pixel, size), raw, h.age);
    samples[lane] = raw;
    if (lane == 0u)
        clipped = 0u;
    GroupMemoryBarrierWithGroupSync();

    uint4 modes = asuint(settings(c.desc, 2u));
    float3 result = f.color;
    uint age = 1u;
    float alpha = 0.0f;
    bool clip = false;
    // The leader also consumes the final moment weight for diffuse history.
    addLocalMoments(f.radiance, local, c.scale);
    if (modes.x != 0u)
    {
        age = min(h.age + 1u, asuint(settings(c.desc, 28u).z));
        alpha = min(settings(c.desc, 3u).z, 1.0f - 1.0f / float(int(age)));
        if (h.weight > 0.0f)
        {
            result = blendHistory(f.radiance, f.color, h.radiance, settings(c.desc, 33u).xyz,
                                  exposure, alpha, clip);
        }
    }
    // Every active probe executes all 64 lanes. The total is constant,
    // and each clipped lane contributes exactly 2047 to the second sum.
    uint votes = WaveActiveCountBits(clip);
    if (WaveIsFirstLane() && votes != 0u)
        InterlockedAdd(clipped, votes * 2047u);
    GroupMemoryBarrierWithGroupSync();

    float3 rgb = product3(result, outputScale);
    globallycoherent RWTexture2D<float4> output = ResourceDescriptorHeap[slot(c.b, modes.w == 0u ? 13u : 14u)];
    output[atlas] = modes.w == 0u ? float4(rgb, 0.0f) : asfloat(pack_rgb9e5(rgb)).xxxx;

    if (lane == 0u)
        storeProbe(c, f, h, outputScale, alpha, age);
}
