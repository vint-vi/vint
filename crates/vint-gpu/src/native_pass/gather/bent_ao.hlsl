// SPDX-License-Identifier: GPL-3.0-or-later
// Checkerboard bent normals and 8x8 ambient occlusion history.
#include "common.hlsl"

float product(float x, float y)
{
    return select((x == 0.0f) | (y == 0.0f), 0.0f, x * y);
}

float3 times(float3 v, float s)
{
    return float3(product(v.x, s), product(v.y, s), product(v.z, s));
}

float median3(float v, float lo, float hi)
{
    float a = min(v, lo);
    bool nan = any(asuint(abs(float3(v, lo, hi))) > 0x7f800000u);
    return select(nan, min(a, hi), max(a, min(max(v, lo), hi)));
}

float4 settings(uint desc, uint row)
{
    bool sharedView = (desc >> 31u) != 0u;
    uint index = select(sharedView, 606783u, min(desc, NULL_VIEW_SLOT));
    ByteAddressBuffer data = ResourceDescriptorHeap[index];
    uint base = select(sharedView, desc << 4u, 0u);
    return asfloat(WaveReadLaneFirst(data.Load4(min(base + row * 16u, RAW_MAX_OFFSET))));
}

float field(uint2 camera, uint offset)
{
    ByteAddressBuffer data = ResourceDescriptorHeap[camera.x];
    return asfloat(WaveReadLaneFirst(data.Load(raw_off(camera.y, offset))));
}

float inner(float3 a, float3 b)
{
    return mad(a.z, b.z, mad(a.x, b.x, product(a.y, b.y)));
}

float lengthSquared(float3 v)
{
    return mad(v.z, v.z, mad(v.x, v.x, v.y * v.y));
}

float3 decodeNormal(float3 rgb)
{
    uint3 bytes = uint3(times(rgb, 255.0f));
    uint packed = (bytes.z << 16u) | (bytes.y << 8u) | bytes.x;
    uint2 oct = uint2(packed, packed >> 12u) & 4095u;
    float2 v = mad(0.000488400517f, float2(oct), -1.0f);
    float z = (1.0f - abs(v.x)) - abs(v.y);
    float shift = saturate(-z);
    float3 n = float3(select(v >= 0.0f, -shift, shift) + v, z);
    return times(n, rsqrt(lengthSquared(n)));
}

float project(float3 v, float3 row)
{
    return mad(row.z, v.z, mad(row.y, v.y, product(row.x, v.x)));
}

float unproject(float3 v, float3 row)
{
    return mad(-row.z, v.z, mad(row.x, v.x, -product(row.y, v.y)));
}

// HLSL trigonometric intrinsics take radians. The source evaluates turns
// reduced to the principal interval and defines exact quadrant zeros.
static const float HALF_PI = 1.57079637f;
static const float INV_TAU = 0.159154937f;

float2 unitCircle(float turns)
{
    float t = turns - round(turns);
    // Preserve signed zero and the rounded conversion to radians. A
    // direct multiply at the intrinsic can cancel the hardware's
    // conversion back to turns, shifting the reconstructed normals.
    float a = select(turns == 0.0f, turns, t * 6.28318548f);
    return float2(select(abs(t) == 0.25f, 0.0f, cos(a)),
                  select(abs(t) == 0.5f, 0.0f, sin(a)));
}

float2 circle(float angle)
{
    float whole = trunc(product(INV_TAU, angle));
    return unitCircle(mad(angle, INV_TAU, -whole));
}

float angleOf(float cosine)
{
    float x = abs(cosine);
    float poly = mad(-0.0187292993f, x, 0.0742610022f);
    poly = mad(x, poly, -0.212114394f);
    poly = mad(x, poly, 1.57072878f);
    float root = sqrt(1.0f - x);
    return select(cosine >= 0.0f, root * poly, mad(-root, poly, 3.14159274f));
}

// This intentionally uses the first estimate alone for horizon lengths.
// A normalized vector or a refined estimate changes the angular cutoff.
float estimate(float length2)
{
    return asfloat(1597463007u - asuint(asint(length2) >> 1));
}

struct Pixel
{
    uint a, b;
    uint params, transform;
    uint2 camera;
    uint2 xy;
    float4 extent;
    float2 pos;
    float2 depthParams;
    float depth;
};

struct Geometry
{
    float2 scale;
    float3 position;
    float3 view;
    float3 normal;
    float2 radii;
    float reciprocal;
};

float horizon(Pixel c, Geometry s, Texture2D<float4> mip, float2 pos, float bound, bool farTap)
{
    float2 uv = float2(product(c.extent.z, pos.x), product(c.extent.w, pos.y));
    float depth = mip.SampleLevel(s0, uv, 0.0f).x;
    float projection = 1.0f / (c.depthParams.y - depth);
    float z = product(c.depthParams.x, projection);
    float3 delta;
    delta.xy = mad(mad(s.scale + s.scale, uv, -s.scale), z, -s.position.xy);
    delta.z = mad(c.depthParams.x, projection, -c.depth);
    float v = inner(delta, s.view);
    float inv = estimate(lengthSquared(delta));
    float distance = product(abs(delta.z), s.reciprocal);
    float a = product(inv, v);
    float b = select(farTap, mad(-inv, v, bound), mad(v, -inv, bound));
    return mad(b, saturate(distance * distance), a);
}

struct Slice
{
    float3 direction;
    float visibility;
    float weight;
};

Slice integrate(float2 axis, float orientation, float angle, float facing,
                float length, float negative, float positive)
{
    float n = product(orientation, angle);
    float lower = mad(-0.698131025f, negative * negative, -0.872663975f);
    float upper = mad(-0.698131025f, positive * positive, -0.872663975f);
    float lo = max(-HALF_PI, mad(-lower, negative, mad(-orientation, angle, -HALF_PI)));
    float hi = min(HALF_PI, mad(upper, positive, mad(-orientation, angle, HALF_PI)));
    float l = mad(orientation, angle, lo);
    float h = mad(orientation, angle, hi);
    float2 l3 = circle(mad(3.0f, l, -n));
    float2 h3 = circle(mad(3.0f, h, -n));
    float2 plus = circle(mad(orientation, angle, h)) + circle(mad(orientation, angle, l));
    float sinN = circle(n).y;
    float z = mad(8.0f, facing, -l3.x) - h3.x;
    float tangent = mad(16.0f, sinN, -l3.y) - h3.y;
    tangent = mad(-3.0f, plus.y, tangent);
    tangent = mad(6.0f, circle(hi).y + circle(lo).y, tangent);
    tangent = product(0.0833333358f, tangent);
    float d = -circle(mad(l, 2.0f, -n)).x - circle(mad(h, 2.0f, -n)).x;
    float visibility = mad(2.0f, facing, d);
    Slice r;
    r.direction = float3(product(tangent, axis.x), product(tangent, axis.y),
                          product(-0.0833333358f, mad(-3.0f, plus.x, z)));
    r.visibility = mad((h + l) * 2.0f, sinN, visibility);
    r.weight = mad(0.15f, 1.0f - length, length);
    return r;
}

Slice sampleSlice(Pixel c, Geometry s, Texture2D<float4> mip, float2 axis, bool second)
{
    float a = product(s.view.z, axis.x);
    float b = product(axis.y, s.view.z);
    float z = mad(axis.x, s.view.y, -product(axis.y, s.view.x));
    float projection = mad(-s.normal.z, z, mad(s.normal.x, b, product(s.normal.y, a)));
    float inv = estimate(mad(z, z, mad(b, b, a * a)));
    float px = product(b, projection);
    float3 projected = float3(select(second, mad(-px, inv, s.normal.x), mad(inv, -px, s.normal.x)),
                              mad(product(a, projection), inv, -s.normal.y),
                              mad(-product(z, projection), inv, -s.normal.z));
    float alignment = mad(axis.x, s.view.x, product(axis.y, s.view.y));
    float2 tangent = mad(s.view.xy, -alignment, axis);
    float signInput = inner(float3(tangent, -product(s.view.z, alignment)), projected);
    float orientation = select((signInput > 0.0f) | (signInput < 0.0f),
        asfloat((asuint(signInput) & 0x80000000u) | 0x3f800000u), 0.0f);
    float square = lengthSquared(projected);
    float facing = saturate(product(inner(projected, s.view), rsqrt(square)));
    float angle = angleOf(facing);
    float2 nearPos = round(float2(product(s.radii.x, axis.x), product(s.radii.x, axis.y)));
    float2 farPos = round(float2(product(s.radii.y, axis.x), product(s.radii.y, axis.y)));
    float posLimit = circle(mad(orientation, angle, HALF_PI)).x;
    float negLimit = circle(mad(orientation, angle, -HALF_PI)).x;
    float plusNear, plusFar, minusNear, minusFar;
    if (second)
    {
        plusNear = horizon(c, s, mip, c.pos + nearPos, posLimit, false);
        plusFar = horizon(c, s, mip, c.pos + farPos, posLimit, true);
        minusNear = horizon(c, s, mip, c.pos - nearPos, negLimit, false);
        minusFar = horizon(c, s, mip, c.pos - farPos, negLimit, true);
    }
    else
    {
        minusNear = horizon(c, s, mip, c.pos - nearPos, negLimit, false);
        minusFar = horizon(c, s, mip, c.pos - farPos, negLimit, true);
        plusFar = horizon(c, s, mip, c.pos + farPos, posLimit, true);
        plusNear = horizon(c, s, mip, c.pos + nearPos, posLimit, false);
    }
    return integrate(axis, orientation, angle, facing, sqrt(square),
                     max(max(minusNear, -1.0f), minusFar), max(max(plusNear, -1.0f), plusFar));
}

float3 orient(float3 v, float3 view)
{
    float xy = mad(view.y, view.y, view.x * view.x);
    float inv = rsqrt(xy);
    float distance = sqrt(xy);
    float x = product(view.y, inv);
    float y = product(-view.x, inv);
    float t = 1.0f + view.z;
    bool tilted = view.z > -1.0f;
    float crossTerm = select(tilted, product(product(x, t), y), 0.0f);
    float xx = select(tilted, mad(x * x, t, -view.z), 1.0f);
    float yy = select(tilted, mad(y * y, t, -view.z), 1.0f);
    float xz = select(tilted, product(distance, y), 0.0f);
    float yz = select(tilted, product(x, distance), 0.0f);
    float3 a = float3(xx, crossTerm, -xz);
    float3 b = float3(crossTerm, yy, yz);
    float3 d = float3(xz, -yz, min(-view.z, 1.0f));
    return mad(v.z, d, mad(v.y, b, times(a, v.x)));
}

float3 bentNormal(Pixel c)
{
    Geometry s;
    Texture2D<float4> normals = ResourceDescriptorHeap[slot(c.b, 3u)];
    float4 encoded = normals.Load(int3(c.xy, 0));
    float3 normal = decodeNormal(encoded.xyz);
    s.normal = float3(project(normal, settings(c.transform, 8u).xyz),
                      project(normal, settings(c.transform, 9u).xyz),
                      project(normal, settings(c.transform, 10u).xyz));
    float4 radius = settings(c.params, 12u);
    bool flag = (uint(product(255.0f, encoded.w)) & 128u) != 0u;
    float mult = select(flag, radius.w, radius.z);
    float base = median3(product(radius.y, mult), 1.0f, settings(c.params, 13u).x);
    float fog = min(10.0f, product(0.02f, c.depth));
    float pos = exp2(1.44269502f * fog);
    float neg = exp2(mad(-1.44269502f, fog, 0.0f));
    float fade = saturate((pos - neg) * (1.0f / (pos + neg)));
    float width = mad(fade * fade, mad(radius.y, mult, -base), base);

    uint layer = asuint(settings(c.params, 2u).z) & 7u;
    uint index = (c.xy.x & 127u) | ((c.xy.y & 127u) << 7u) | (layer << 14u);
    Buffer<float4> noise = ResourceDescriptorHeap[slot(c.a, 48u)];
    uint word = asuint(noise[min(index, BUF_MAX_INDEX)].x);
    float angular = 0.5f + float(word & 255u);
    float radial = 0.5f + float((word >> 8u) & 255u);
    // (byte + 0.5) / 256 is exact. Its fractional part is unchanged
    // by the four integer offsets used by the two horizon slices.
    float jitter = radial * 0.00390625f;
    float2 u = float2(jitter, jitter + 1.0f) * 0.5f;
    s.radii = mad(u * u, width, 1.3f);
    s.scale = 1.0f / float2(settings(c.transform, 4u).x, settings(c.transform, 5u).y);
    float2 uv = float2(product(c.extent.z, c.pos.x), product(c.extent.w, c.pos.y));
    float2 p = mad(s.scale + s.scale, uv, -s.scale);
    s.position = float3(product(p.x, c.depth), product(p.y, c.depth), c.depth);
    float square = mad(s.position.y, s.position.y, s.position.x * s.position.x);
    s.view = times(-s.position, rsqrt(mad(-c.depth, -c.depth, square)));
    s.reciprocal = product(settings(c.params, 15u).w, 1.0f / c.depth);

    Texture2D<float4> mip = ResourceDescriptorHeap[slot(c.b, 5u)];
    Slice b = sampleSlice(c, s, mip, circle(mad(0.00613592332f, angular, HALF_PI)), true);
    Slice a = sampleSlice(c, s, mip, unitCircle(angular * 0.0009765625f), false);
    float3 first = orient(a.direction, s.view);
    float3 second = orient(b.direction, s.view);
    float3 combined = float3(mad(second.x, b.weight, product(first.x, a.weight)),
                             mad(first.y, a.weight, product(second.y, b.weight)),
                             mad(first.z, a.weight, product(second.z, b.weight)));
    float integral = mad(b.visibility, b.weight, product(a.visibility, a.weight));
    float visibility = max(0.01f, product(0.125f, integral));
    float3 bent = float3(unproject(combined, settings(c.transform, 0u).xyz),
                         unproject(combined, settings(c.transform, 1u).xyz),
                         unproject(combined, settings(c.transform, 2u).xyz));
    return times(times(bent, visibility), rsqrt(lengthSquared(bent)));
}

groupshared float4 tile[64];

struct Filter
{
    float3 direction;
    float weightedAO;
    float weight;
    float lo, hi;
};

// The interpolation taps measure length in x,y,z order, whereas the
// view-space geometry starts with y. Preserve the rounded first square.
float filterLength(float3 v)
{
    return mad(v.z, v.z, mad(v.y, v.y, v.x * v.x));
}

float4 neighbour(int2 local)
{
    uint2 xy = uint2(clamp(local, 0, 7));
    return tile[xy.y * 8u + xy.x];
}

void addTap(inout Filter acc, float4 value, float target, float limit, bool first)
{
    if (limit > value.w)
    {
        float ratio = product(abs(value.w - target), 1.0f / max(1e-5f, value.w));
        // Keep the translated multiply separate from the saturating add.
        float weight = saturate(max(product(6.66666651f, -ratio), -1.0f) + 1.0f);
        float square = filterLength(value.xyz);
        float length = sqrt(square);
        float inv = rsqrt(square);
        float3 scaled = times(value.xyz, weight);
        if (first)
        {
            acc.direction = times(scaled, inv);
            acc.weightedAO = product(length, weight);
        }
        else
        {
            acc.direction = mad(scaled, inv, acc.direction);
            acc.weightedAO = mad(length, weight, acc.weightedAO);
        }
        acc.weight += weight;
        acc.lo = min(acc.lo, length);
        acc.hi = max(acc.hi, length);
    }
}

float largest(float4 v)
{
    return max(max(max(v.x, v.y), v.z), v.w);
}

float history(Pixel c, Filter filter, bool skip, float2 motion)
{
    float2 prev = c.pos + motion;
    int2 xy = int2(prev);
    if (asuint(settings(c.params, 2u).x) == 0u || any(xy < 0) ||
        !all(float2(xy) < c.extent.xy) || skip)
        return 1.0f;

    Texture2D<float4> depth = ResourceDescriptorHeap[slot(c.b, 2u)];
    float2 uv = float2(product(field(c.camera, 76u), prev.x), product(field(c.camera, 80u), prev.y));
    float4 z = abs(depth.GatherRed(s1, uv));
    float4 diff = z - c.depth;
    float4 adjusted = settings(c.params, 16u).w + diff;
    float scale = 1.0f / max(1e-5f, c.depth);
    float error = min(product(largest(abs(diff)), scale), product(largest(abs(adjusted)), scale));
    if (!(error < 0.125f) || !all(field(c.camera, 56u) > z))
        return 1.0f;

    Texture2D<uint4> flags = ResourceDescriptorHeap[slot(c.b, 4u)];
    uint packed = flags.Load(int3(xy, 0)).x;
    float ao = float((packed >> 4u) & 3u);
    float2 threshold = settings(c.params, 11u).zw;
    float inverse = 1.0f / (threshold.x - threshold.y);
    if ((asuint(inverse) & 0x7fffffffu) == 0x7f800000u)
        inverse = abs(inverse);
    float clipped = median3(product(0.333333343f, ao), filter.lo, filter.hi);
    float delta = abs(mad(0.333333343f, ao, -clipped)) - threshold.y;
    return saturate(product(inverse, delta));
}

uint2 depthPosition(Pixel c, uint2 xy)
{
    float2 uv = c.extent.zw * float2(xy);
    return uint2(float2(field(c.camera, 68u), field(c.camera, 72u)) * uv);
}

float linearDepth(Pixel c, float z)
{
    return product(c.depthParams.x, 1.0f / (c.depthParams.y - z));
}

[WaveSize(64)]
[numthreads(8, 8, 1)]
void main(uint3 gid : SV_GroupID, uint3 tid : SV_GroupThreadID)
{
    Pixel c;
    c.a = ud[1].x;
    c.b = ud[1].y;
    c.params = entry(c.b, 9u);
    c.transform = entry(c.b, 8u);
    c.extent = settings(c.params, 1u);
    uint desc = entry(c.b, 1u);
    c.camera = uint2(rawSlot(desc), WaveReadLaneFirst(bias(desc)));
    c.depthParams = float2(field(c.camera, 8u), field(c.camera, 12u) + 1.0f);
    uint2 local = tid.xy;
    uint2 pair = gid.xy * 8u + local;
    c.xy = uint2(2u * pair.x + (pair.y & 1u), pair.y);
    c.pos = float2(c.xy) + 0.5f;
    uint2 other = uint2(c.xy.x ^ 1u, c.xy.y);
    Texture2D<float4> depth = ResourceDescriptorHeap[slot(c.a, 94u)];
    uint2 uv = depthPosition(c, c.xy);
    float z = abs(depth.Load(int3(uv, 0)).x);
    c.depth = linearDepth(c, z);
    bool skip = z == 0.0f;
    if (!skip && all(asuint(settings(entry(c.a, 123u), 157u).zw) != 0u))
    {
        Texture2D<uint4> mask = ResourceDescriptorHeap[slot(c.a, 56u)];
        skip = mask.Load(int3(uv >> 4u, 0)).x != 0u;
    }

    float3 bent = 0.0f;
    if (!skip)
        bent = bentNormal(c);
    tile[local.y * 8u + local.x] = float4(bent, c.depth);
    GroupMemoryBarrierWithGroupSync();

    Filter f = (Filter)0;
    f.lo = f.hi = sqrt(filterLength(bent));
    float3 adjacent = bent;
    if (!skip)
    {
        float target = linearDepth(c, abs(depth.Load(int3(depthPosition(c, other), 0)).x));
        float limit = field(c.camera, 56u);
        int2 center = int2(local);
        int dx = select((pair.y & 1u) == 0u, 1, -1);
        addTap(f, float4(bent, c.depth), target, limit, true);
        addTap(f, neighbour(center + int2(dx, 0)), target, limit, false);
        addTap(f, neighbour(center + int2(0, 1)), target, limit, false);
        addTap(f, neighbour(center - int2(0, 1)), target, limit, false);
        if (f.weight > 0.0f)
        {
            float inv = 1.0f / f.weight;
            float3 average = times(f.direction, inv);
            float ao = product(f.weightedAO, inv);
            adjacent = times(times(average, ao), rsqrt(lengthSquared(average)));
        }
    }
    Texture2D<float4> velocity = ResourceDescriptorHeap[slot(c.a, 65u)];
    float2 motion = velocity.Load(int3(c.xy, 0)).xy;
    globallycoherent RWTexture2D<float4> output = ResourceDescriptorHeap[slot(c.b, 7u)];
    output[c.xy] = float4(mad(bent, 0.5f, 0.5f), 0.0f);
    output[other] = float4(mad(adjacent, 0.5f, 0.5f), 0.0f);

    float value = history(c, f, skip, motion);
    // A single wave contains two independent 4x8 halves. Each lane
    // contributes at most 255 per halfword, so the sum cannot carry
    // between numerator and denominator. There is no shared accumulator
    // to initialize or fence. Keep the original global UAV ordering.
    uint contribution = 0u;
    if (!skip && value >= 0.0f)
        contribution = 0x00ff0000u | uint(product(255.0f, value));
    uint2 sums = WaveActiveSum(select(local.x < 4u, uint2(contribution, 0u), uint2(0u, contribution)));
    AllMemoryBarrierWithGroupSync();
    if (local.y == 0u && (local.x & 3u) == 0u)
    {
        uint sum = select(local.x < 4u, sums.x, sums.y);
        if (!skip)
        {
            float count = product(0.00392156886f, float(sum >> 16u));
            value = 1.0f;
            if (count > 0.0f)
                value = product(product(0.00392156886f, float(sum & 65535u)), 1.0f / count);
        }
        globallycoherent RWTexture2D<float4> rejection = ResourceDescriptorHeap[slot(c.b, 6u)];
        rejection[pair >> uint2(2u, 3u)] = float4(saturate(value), c.depth, 0.0f, 0.0f);
    }
}
