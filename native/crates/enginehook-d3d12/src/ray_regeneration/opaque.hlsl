// VINT, 2026-12-30. Adapted from the VINT renderer for EngineHook.
// Indirect specular adapter. All writes are private to Vint. Three distinct
// DX12 pipelines share these transforms but never share a temporal history.
cbuffer Adapter : register(b0) {
    uint2 fullSize;
    float2 pixelJitter;
    float2 focal;
    float2 reversedZ;
    float4 previousZAxis;
    float4 previousXAxis;
    float4 previousYAxis;
    float2 previousFocal;
    float historyBlend;
    // The VINT_RAY_VIEW choice. For glass, whether title velocity is bound.
    uint beerView;
    float4 viewX;
    float4 viewY;
    float4 viewZ;
};

#ifdef BEER_FULL
static const uint SCALE = 1;
#elif defined(GLASS)
static const uint SCALE = 4;
#else
static const uint SCALE = 2;
#endif

// Keep linear radiance within the provider's working range. Bright daylight
// in title units can lose green before reaching the nominal FP16 limit.
// A fixed binary scale is exact for normal half values and keeps history
// in the same units across exposures. Distance and BRDF guides are unscaled.
static const float RADIANCE_UNIT = 128.0;

float3 unpackNormal(float2 uv) {
    float2 p = uv * 2.0 - 1.0;
    float3 n = float3(p, 1.0 - abs(p.x) - abs(p.y));
    n.xy -= sign(p) * saturate(-n.z);
    return normalize(n);
}

float2 oct12(uint bits) {
    return (uint2(bits, bits >> 12) & 4095u) * (1.0 / 4095.0);
}

// AMD's fit of the GGX directional albedo, from its denoiser guide. `f0` is the
// reflectance at normal incidence and `nov` the cosine of the view angle.
float3 specularGuide(float3 f0, float rough, float nov) {
    float a = rough * rough;
    nov = saturate(nov);
    float4 x = float4(1.0, nov, nov * nov, nov * nov * nov);
    float4 y = float4(1.0, a, a * a, a * a * a);
    const float2x2 m1 = float2x2(0.99044, -1.28514, 1.29678, -0.755907);
    const float3x3 m2 = float3x3(1.0, 2.92338, 59.4188, 20.3225, -27.0302, 222.592,
                                 121.563, 626.13, 316.627);
    const float2x2 m3 = float2x2(0.0365463, 3.32707, 9.0632, -9.04756);
    const float3x3 m4 = float3x3(1.0, 3.59685, -1.36772, 9.04401, -16.3174, 9.22949,
                                 5.56589, 19.7886, -20.2123);
    float bias = dot(mul(m1, x.xy), y.xy) / dot(mul(m2, x.xyw), y.xyw);
    float scale = dot(mul(m3, x.xy), y.xy) / dot(mul(m4, x.xzw), y.xyw);
    bias *= saturate(f0.g * 50.0); // no reflection from a material without any
    return saturate(f0 * max(scale, 0.0) + max(bias, 0.0));
}

// Title velocity belongs to the opaque surface behind a pane. As the title's own
// glass history does (34992f2b65a789a5), follow it only when that surface lies
// within an eighth of its distance, such as a cabin behind its window.
float2 glassMotion(float2 camera, float2 object, float paneZ, float behindZ) {
    bool attached = abs(behindZ - paneZ) < 0.125 * max(behindZ, 0.001);
    return attached && all(isfinite(object)) ? object : camera;
}

#ifdef BEER_RAW
// LMB rr_frontdoor: compare the GGX lobes at both receivers for the
// *same hit*. Camera-relative world coordinates keep the subtraction local.
#ifdef BEER_ROUGH
static const float BEER_LIMIT = 0.38;
float broadWeight(float r) {
    return smoothstep(0.12, 0.22, r) * (1 - smoothstep(0.29, BEER_LIMIT, r));
}
#else
static const float BEER_LIMIT = 0.20;
#endif
float3 beerUnit(float3 v) {
    return v * rsqrt(max(dot(v,v), 1.e-18));
}

float beerPreviousZ(float cameraZ, float3 n, float rough, float4 prior) {
    bool match = prior.w > 0 && abs(prior.w + cameraZ) < max(0.05, -cameraZ * 0.08) &&
        dot(n,unpackNormal(prior.xy)) > 0.95 && abs(prior.z - rough) < 0.04;
    return match ? -prior.w : cameraZ;
}

float3 beerPosition(int2 p, float z) {
    float2 screen = (float2(p) + 0.5 - pixelJitter) / float2(fullSize);
    float2 xy = (screen - 0.5) * float2(2,-2) / focal;
    return (viewX.xyz * xy.x + viewY.xyz * xy.y - viewZ.xyz) * z;
}

float beerLobe(float3 n, float rough, float3 view, float3 ray) {
    float nh = saturate(dot(n, beerUnit(view + ray)));
    float alpha = max(rough * rough, 1.e-3);
    float a2 = alpha * alpha;
    float d = nh * nh * (a2 - 1.0) + 1.0;
    return a2 / max(d * d, 1.e-12);
}

// The packed vector is the sampled GGX facet, not the ray. The title's spatial
// filter (ff6fdf23ce0b9048) reflects the owner's camera ray about it too.
// `there` is the owner's camera-relative position.
float3 beerRay(float3 there, uint code) {
    return beerUnit(reflect(beerUnit(there), unpackNormal(oct12(code))));
}

float beerReuse(float3 here, float3 view, float3 n, float rough, float3 there,
                float3 otherN, float otherRough, uint code, float metres) {
    float3 ray = beerRay(there, code);
    // A sky miss is a direction at infinity, never a nearby point.
    float3 dir = metres >= 65504.0 ? ray : beerUnit((there - here) + ray * metres);
    if (!(dot(n, dir) > 0.0) || !(dot(otherN, ray) > 0.0)) return 0.0;
    float mine = beerLobe(n, rough, view, dir);
    float theirs = beerLobe(otherN, otherRough, beerUnit(-there), ray);
    return saturate(mine / max(theirs, 1.e-12));
}
#endif

#ifndef RESOLVE
Texture2D<float3> radiance : register(t0);
Texture2D<float2> distances : register(t1);
Texture2D<uint> metadata : register(t2);
#if defined(WATER)
Texture2D<float> geometryDepth : register(t3);
Texture2D<float4> surface : register(t4);
#elif defined(GLASS)
Texture2D<uint2> pane : register(t3);
Texture2D<float2> velocity : register(t4);
Texture2D<float> behindDepth : register(t5);
#else
Texture2D<float> rayDepth : register(t3);
Texture2D<float2> velocity : register(t4);
Texture2D<float4> surface : register(t5);
Texture2D<float4> reflectance : register(t6);
Texture2D<float> geometryDepth : register(t7);
#endif

RWTexture2D<float> linearZ : register(u0);
RWTexture2D<float4> motion : register(u1);
RWTexture2D<float4> normal : register(u2);
RWTexture2D<float4> albedo : register(u3);
RWTexture2D<float4> noisy : register(u4);
RWTexture2D<float4> geometry : register(u5);
#ifdef BEER_RAW
#ifdef BEER_ROUGH
RWTexture2D<float2> offsetOut : register(u7);
#endif
RWTexture2D<uint> owners : register(u6);
Texture2D<float4> previousGeometry : register(t8);
#endif

// Every surface supplies its own normal, roughness and reversed depth.
// Water and glass do not use the G-buffer of the object behind them.
float4 guides(uint2 p) {
#ifdef GLASS
    uint2 s = pane[p];
    uint bits = s.x;
    float rough = float((bits >> 24) & 31u) / 31.0;
    float depth = asfloat(s.y);
    if (bits == 0 || bits == 0xffffffffu || !isfinite(depth) || depth <= 0)
        return 0;
#else
    float4 s = surface[p];
    uint4 channels = uint4(round(s * 255.0));
    uint bits = channels.x | (channels.y << 8) | (channels.z << 16);
    float depth = geometryDepth[p];
#ifdef WATER
    if ((bits | channels.w) == 0 || !isfinite(depth) || depth <= 0) return 0;
    float rough = float(channels.w & 63u) / 63.0;
#else
    float rough = s.w;
#endif
#endif
    float z = reversedZ.y / max(1.e-8, abs(depth) + reversedZ.x);
    return float4(oct12(bits), rough, min(z,65504.0));
}

bool traced(uint code, float d) {
    return code != 0xffffffffu && (code >> 30) == 2u &&
        (d > 0.0 || d == -1.0) && isfinite(d);
}

#ifdef BEER_FULL
// Select a measured ray before AMD filters the signal. Never multiply the
// number of traced rays or fabricate a hit behind a disocclusion.
bool selectRay(int2 p, float4 site, inout uint2 ray, out float distanceAtPixel) {
    distanceAtPixel = 0;
    if (!(site.w > 0) || site.z >= BEER_LIMIT) return false;
    float3 here = beerPosition(p, site.w);
    float3 view = beerUnit(-here);
    float3 n = unpackNormal(site.xy);
    float best = 0;
    [loop] for (int i = 0; i < 9; ++i) {
        int cell = i == 0 ? 4 : (i <= 4 ? i - 1 : i);
        int2 q = p / 2 + int2(cell % 3, cell / 3) - 1;
        if (any(q < 0) || any(q >= int2(fullSize / 2))) continue;
        uint word = metadata[q];
        float hit = distances[q].x;
        if (word == 0xffffffffu || (word & 0x20000000u) || !isfinite(hit) || hit == 0) continue;
        int2 owner = q * 2 + int2((word >> 24) & 1u, (word >> 25) & 1u);
        float4 other = guides(owner);
        float depth = rayDepth[q];
        if (!(depth > 0.02 && depth < 10000 && other.w > 0) ||
            abs(other.w - depth) > max(0.01, depth * 0.02)) continue;
        if (hit < 0 || hit >= 10000) hit = 65504;
        if (all(owner == p)) {
            ray = q;
            distanceAtPixel = hit;
            return true;
        }
        float3 otherN = unpackNormal(other.xy);
        if (abs(other.w - site.w) > 0.025 * site.w || dot(n,otherN) < 0.9 ||
            abs(site.z - other.z) > 0.06) continue;
        float3 there = beerPosition(owner, depth);
        float reuse = beerReuse(here, view, n, site.z, there, otherN, other.z, word, hit);
        float2 offset = owner - p;
        float score = reuse / (1.0 + dot(offset, offset));
        if (score <= max(best, 0.035)) continue;
        best = score;
        ray = q;
        distanceAtPixel = hit >= 65504 ? hit : length(there - here + beerRay(there, word) * hit);
    }
    return best > 0;
}
#endif

[numthreads(8, 8, 1)]
void main(uint2 p : SV_DispatchThreadID) {
    if (any(p >= fullSize)) return;
    float4 site = guides(p);
    geometry[p] = site;
#ifdef BEER_ROUGH
    // Validate at full receiver resolution even for sparse or missing rays.
    float2 offset = 65504;
    [branch] if (historyBlend > 0 && site.w > 0 && broadWeight(site.z) > 0) {
        float2 v = velocity[p] + float2(viewX.w,viewY.w) - pixelJitter;
        int2 step = int2(round(clamp(v,-16.0,16.0)));
        int2 prev = int2(p) + step;
        if (all(abs(v) < 12) && all(prev >= 0) && all(prev < int2(fullSize))) {
            float4 old = previousGeometry[prev];
            float2 uvNow = (p + 0.5 - pixelJitter) / fullSize;
            float2 xyNow = (uvNow - 0.5) * float2(2,-2) / focal;
            float predicted = -dot(float4(float3(xyNow,-1)*site.w,1),previousZAxis);
            if (old.w > 0 && abs(old.w-predicted) < max(0.015,0.018*predicted) &&
                abs(old.z-site.z) < 0.035 && dot(unpackNormal(site.xy),unpackNormal(old.xy)) > 0.98)
                offset = step;
        }
    }
    offsetOut[p] = offset;
#endif
    if (any(p & (SCALE-1u))) return;
    uint2 r = p / SCALE;
    uint2 ray = p >> 1;
#ifdef BEER_FULL
    float selectedHit;
    bool found = selectRay(int2(p), site, ray, selectedHit);
#endif
#ifdef GLASS
    // The alpha pass traces a rotating subcell of each 2x2 ray block.
    // Compact the sparse signal, never treating absent rays as black.
    // Ambiguous blocks (e.g. a change of sampling density) stay native.
    uint unique = 0;
    [unroll] for (uint i=0; i<4; ++i) {
        uint2 q = (p >> 1) + uint2(i & 1u, i >> 1);
        if (traced(metadata[q], distances[q].x) && any(radiance[q] > 0.0)) {
            unique++;
            ray = q;
        }
    }
#endif
    uint code = metadata[ray];
    uint2 samplePixel = ray * 2u + (uint2(code >> 24, code >> 25) & 1u);
    float d = distances[ray].x;
#ifdef BEER_FULL
    bool owned = found && all(samplePixel == p);
    samplePixel = p;
    d = found ? selectedHit : 0;
#endif
    float3 raw = radiance[ray];
    // Use the traced receiver's own normal. The packed vector is a sampled
    // facet, which departs from the surface normal as roughness grows.
    float4 s = guides(samplePixel);
    float2 uv = s.xy;
#ifdef BEER_RAW
#ifdef BEER_FULL
    owners[r] = owned ? 1u : 0u;
#else
    owners[r] = code;
#endif
#endif
    float3 n = unpackNormal(uv);
#if defined(WATER) || defined(GLASS) || defined(BEER_FULL)
    float z = s.w;
#else
    float z = rayDepth[ray];
#endif
    float2 screen = (samplePixel + 0.5 - pixelJitter) / fullSize;
    float2 ndc = (screen - 0.5) * float2(2,-2);
    float4 pos = float4(float3(ndc / focal, -1.0) * z, 1.0);
    float previousZ = dot(pos, previousZAxis);
#if defined(WATER) || defined(GLASS)
    // Reproject the camera-relative surface. The late alpha velocity
    // pass has not executed yet. Depth discontinuities are rejected.
    // The title's water resolve binds no velocity, so waves keep this.
    float2 previous = float2(dot(pos, previousXAxis),dot(pos, previousYAxis));
    float2 mv = previous * previousFocal * float2(0.5,-0.5) / max(-previousZ,0.01)
              + 0.5 - screen;
#ifdef WATER
    float3 f0 = 0.0204;
#else
    float3 f0 = 0.04;
    [branch] if (beerView != 0) {
        float behind = reversedZ.y / max(1.e-8, abs(behindDepth[samplePixel]) + reversedZ.x);
        mv = glassMotion(mv, velocity[samplePixel] / float2(fullSize), z, behind);
    }
#endif
#else
    float2 mv = velocity[samplePixel] / float2(fullSize);
#ifdef BEER_RAW
    // Title velocity follows moving objects. For pixels departing from
    // camera-only motion, recover signed depth motion at the prior receiver.
    float2 prevPx = (screen + mv) * fullSize + float2(viewX.w, viewY.w);
    float2 cameraUV = float2(dot(pos,previousXAxis), dot(pos,previousYAxis))
        * previousFocal * float2(0.5,-0.5) / max(-previousZ,0.01) + 0.5;
    float2 residual = (screen + mv - cameraUV) * fullSize;
    [branch] if (beerView != 1 && historyBlend > 0 && previousZ < -0.01 &&
        all(prevPx >= 0) && all(prevPx < fullSize) && dot(residual,residual) > 0.25) {
        float4 prior = previousGeometry[uint2(prevPx)];
        previousZ = beerPreviousZ(previousZ, n, s.z, prior);
    }
#endif
    float3 encoded = saturate(reflectance[samplePixel].rgb);
    float3 q = encoded * encoded;
    float3 f0 = q * (2.0 - q);
#endif
    // For the guide only. The game's lighting pass still applies its
    // original BRDF to unmodulated radiance.
    float3 view = -normalize(viewX.xyz*pos.x + viewY.xyz*pos.y + viewZ.xyz*pos.z);
    float3 specular = specularGuide(f0, s.z, dot(n, view));
#ifdef BEER_RAW
    bool usable = code != 0xffffffffu && (code & 0x20000000u) == 0 &&
        isfinite(d) && d != 0.0 && all(samplePixel < fullSize);
    if (d < 0.0 || d >= 10000.0) d = 65504.0;
#else
    bool usable = traced(code,d);
#endif
    bool guideValid = s.w > 0 && all(isfinite(s)) && s.z >= 0 && s.z <= 1;
#if defined(WATER) || defined(GLASS)
    // These grids store no traced depth to compare. A facet far from the
    // surface normal shows a ray that belongs to something else.
    guideValid = guideValid && dot(n, unpackNormal(oct12(code))) > 0.90;
#endif
    bool valid = usable && z > 0.02 && z < 10000.0 &&
        abs(s.w - z) <= max(0.01, z * 0.02) &&
        guideValid && previousZ < -0.01 &&
        all(isfinite(mv)) && all(abs(mv) < 2.0) && all(isfinite(specular)) &&
        all(isfinite(raw)) && all(raw >= 0.0);
#ifdef GLASS
    valid = valid && unique == 1;
#endif
    // Depth zero excludes missing rays. Sky misses have real radiance.
    linearZ[r] = valid ? -z : 0.0;
    motion[r] = valid ? float4(mv, previousZ + z, 0) : 0.0;
    normal[r] = valid ? float4(uv, s.z, 0.0) : float4(0.5, 0.5, 1.0, 0.0);
    albedo[r] = valid ? float4(specular, 1.0) : 0.0;
    noisy[r] = valid ? float4(raw / RADIANCE_UNIT, d == -1.0 ? 10000.0 : min(d,65504.0)) : 0.0;
}
#else
Texture2D<float> linearZ : register(t0);
Texture2D<float4> normal : register(t1);
Texture2D<float4> noisy : register(t2);
Texture2D<float4> filtered : register(t3);
Texture2D<float4> geometry : register(t4);
Texture2D<uint> history : register(t5);
RWTexture2D<float4> replacement : register(u0);
#ifdef AUDIT
RWTexture2D<float4> audit : register(u1);
#endif

#if defined(AUDIT) && !defined(BEER_ROUGH)
Texture2D<float4> amdView : register(t7);
#endif

#ifdef BEER_RAW
Texture2D<uint> owners : register(t6);

static const float3 BEER_LUMA = float3(0.2126, 0.7152, 0.0722);
static const int2 BEER_RING[8] = {
    int2(-2,0), int2(2,0), int2(0,-2), int2(0,2),
    int2(-2,-2), int2(2,-2), int2(-2,2), int2(2,2)
};

// Compress luminance for averaging only. VINT has no verified exposure
// binding here, so use the title's local history as a linear brightness scale.
float3 beerTone(float3 rgb, float scale) {
    return rgb / (1.0 + dot(rgb, BEER_LUMA) / scale);
}

float3 beerUntone(float3 rgb, float scale) {
    return rgb / max(1.0 - dot(rgb, BEER_LUMA) / scale, 1.e-5);
}

float3 beerOwner(float3 denoised, float3 raw, float scale, float rough) {
    float limit = 0.5 * max(scale, dot(denoised, BEER_LUMA));
    float strength = 0.40 * (1.0 - smoothstep(0.035, 0.12, rough));
    return denoised + strength * clamp(raw - denoised, -limit, limit);
}

// LMB's same-surface test works in inverse depth, which varies linearly
// across a projected plane. Ignore creases and abrupt depth discontinuities.
float slope(float centre, int2 p, int2 axis) {
    float left = geometry[p - axis].w;
    float right = geometry[p + axis].w;
    float back = centre - rcp(max(left, 1.e-6));
    float fore = rcp(max(right, 1.e-6)) - centre;
    if (any(p - axis < 0)) back = fore;
    if (any(p + axis >= int2(fullSize))) fore = back;
    if (fore * back <= 0.0) return 0.0;
    bool straight = abs(fore - back) <= 0.025 * centre;
    float delta = abs(fore) < abs(back) ? fore : back;
    return abs(delta) <= (straight ? 0.1 : 0.025) * centre ? delta : 0.0;
}
#endif

float3 rgb9e5(uint b) {
    return float3(uint3(b, b >> 9, b >> 18) & 511u) * exp2(int(b >> 27) - 24);
}

#ifdef BEER_DETAIL
// Look for structure in the full-resolution reflection, before lighting.
// A centre spike on a uniform patch has no contrast between opposite taps.
static const float3 DETAIL_LUMA = float3(0.2126, 0.7152, 0.0722);
#ifdef WATER
static const float2 DETAIL_FADE = float2(0.16,0.30);
static const float DETAIL_ALLOWANCE = 0.10;
#else
static const float2 DETAIL_FADE = float2(0.065,0.16);
static const float DETAIL_ALLOWANCE = 0.16;
#endif
float2 detailAxis(float a, float c, float b) {
    float lo = min(a,b), hi = max(a,b);
    float scale = max(a+b,1.e-4);
    float outside = abs(c-clamp(c,lo,hi)) / scale;
    float support = smoothstep(0.05,0.20,(hi-lo)/scale) * (1-smoothstep(0.02,0.10,outside));
    // Steepen a softened step without overshoot or changing a linear ramp.
    float target = clamp(c + 0.55*(c-0.5*(a+b)),lo,hi);
    return float2(target,support);
}

float detailMatch(float4 g, float3 n, float4 other) {
    float depth = abs(g.w-other.w)/max(g.w,1.e-5);
    return (1-smoothstep(0.008,0.02,depth)) *
           (1-smoothstep(0.015,0.045,abs(g.z-other.z))) *
           smoothstep(0.96,0.995,dot(n,unpackNormal(other.xy)));
}

float2 detailTap(int2 p, float4 g, float3 n) {
    // Out-of-bounds loads return zero depth, so border pairs have no weight.
    return float2(dot(rgb9e5(history[p]),DETAIL_LUMA), detailMatch(g,n,geometry[p]));
}

// xy are horizontal, zw vertical. A single axis can recover an edge, but
// all four neighbours must agree on geometry before suppressing a speckle.
float detailGain(float base, float c, float4 taps, float4 matches) {
    float2 x = detailAxis(taps.x,c,taps.y);
    float2 y = detailAxis(taps.z,c,taps.w);
    float2 pair = matches.xz*matches.yw;
    float2 w = float2(x.y,y.y)*pair;
    float target = dot(float2(x.x,y.x),w)/max(w.x+w.y,1.e-5);
    float edge = lerp(base,target,0.86*max(w.x,w.y));
    float lo = min(min(taps.x,taps.y),min(taps.z,taps.w));
    float hi = max(max(taps.x,taps.y),max(taps.z,taps.w));
    float stable = lerp(edge,clamp(edge,0.94*lo,1.06*hi),0.70*pair.x*pair.y);
    return clamp((stable-base)/max(base,1.e-5),-0.12,0.12);
}

float3 detailLimit(float3 colour, float3 native, float gain, float allowance) {
    // Scale RGB together. Interpolate only within the existing disagreement
    // or the surface allowance, whichever is larger. This also protects
    // saturated water reflections where luminance error alone can be small.
    float3 delta = colour*gain;
    float error = dot(abs(colour-native),DETAIL_LUMA);
    float proposed = dot(abs(colour+delta-native),DETAIL_LUMA);
    float budget = allowance*max(dot(native,DETAIL_LUMA),1.e-4);
    float fraction = proposed > max(error,budget)
        ? saturate((budget-error)/max(proposed-error,1.e-8)) : 1;
    return colour + fraction*delta;
}

float3 detailResolve(int2 p, float4 g, float3 n, float3 native, float3 colour) {
    float2 left = detailTap(p-int2(1,0),g,n);
    float2 right = detailTap(p+int2(1,0),g,n);
    float2 up = detailTap(p-int2(0,1),g,n);
    float2 down = detailTap(p+int2(0,1),g,n);
    float gain = detailGain(dot(colour,DETAIL_LUMA),dot(native,DETAIL_LUMA),
        float4(left.x,right.x,up.x,down.x),float4(left.y,right.y,up.y,down.y));
    float3 result = detailLimit(colour,native,gain,DETAIL_ALLOWANCE);
    float fade = 1-smoothstep(DETAIL_FADE.x,DETAIL_FADE.y,g.z);
    return lerp(colour,result,historyBlend*fade);
}
#endif

#ifdef BEER_ROUGH
Texture2D<float2> offsets : register(t7);
Texture2D<float4> priorColour : register(t8);

float3 stableBroad(float3 current, float3 mean, float3 sigma, float3 prior, float speed) {
    // Keep a changing highlight responsive. Reject large lighting changes
    // before clipping so stale history cannot follow a departing object.
    float3 radius = 1.5 * sigma + 0.08 * mean;
    float difference = dot(abs(prior-current),BEER_LUMA) / max(dot(current+mean,BEER_LUMA),1.e-4);
    float trust = (1-smoothstep(0.08,0.38,difference)) * (1-smoothstep(1,10,speed));
    return lerp(current, clamp(prior, mean-radius, mean+radius), 0.48*trust);
}

float3 broadResolve(int2 p, float4 g, float3 n, float2 plane, float3 current) {
    float3 total = 0, squares = 0;
    float mass = 0;
    float invZ = rcp(g.w);
    [unroll] for (int j=0; j<9; ++j) {
        int2 delta = int2(j%3,j/3)-1;
        int2 at = p + delta;
        if (j==4 || any(at<0) || any(at>=int2(fullSize))) continue;
        float4 other = geometry[at];
        float error = abs(rcp(max(other.w,1.e-6)) - invZ - dot(plane,delta));
        if (error > 0.012*invZ || dot(n,unpackNormal(other.xy)) < 0.98) continue;
        float w = saturate(1-abs(g.z-other.z)/0.055);
        float3 c = rgb9e5(history[at]);
        total += w*c;
        squares += w*c*c;
        mass += w;
    }
    if (mass < 3) return current;
    float3 mean = total/mass;
    float3 sigma = sqrt(max(squares/mass-mean*mean,0));
    // Limit isolated spikes without imposing an absolute HDR ceiling.
    float3 bound = mean*1.35 + 2.5*sigma;
    float cap = dot(bound,BEER_LUMA)/max(dot(current,BEER_LUMA),1.e-5);
    float3 result = lerp(current*clamp(cap,0.55,1),mean,0.24);
    float2 delta = offsets[p];
    [branch] if (all(abs(delta)<=12)) {
        float3 old = priorColour[p+int2(delta)].rgb;
        if (all(isfinite(old))) result = stableBroad(result,mean,sigma,old,length(delta));
    }
    return lerp(current,result,historyBlend*broadWeight(g.z)*smoothstep(3,5,mass));
}
#endif

[numthreads(8, 8, 1)]
void main(uint2 p : SV_DispatchThreadID) {
    if (any(p >= fullSize)) return;
    float4 g = geometry[p];
    float3 n = unpackNormal(g.xy);
    float3 native = rgb9e5(history[p]);
    float3 sum = 0;
    float weight = 0;
    float changed = 0;
#ifdef BEER_RAW
    // Do no neighbour work for a guaranteed native pixel. Still write audit.
    bool guided = beerView != 1;
    bool eligible = g.w > 0 && historyBlend > 0 && g.z < (guided ? BEER_LIMIT : 0.12);
    float3 here = beerPosition(int2(p), g.w);
    float3 view = beerUnit(-here);
    float localScale = max(dot(native, BEER_LUMA), 1.e-3);
    bool direct = false;
    float3 brightest = 0;
    float peak = 0, second = 0, peakWeight = 1;
    int accepted = 0;
    float inverse = rcp(max(g.w, 1.e-6));
    float2 plane = float2(slope(inverse, p, int2(1,0)), slope(inverse, p, int2(0,1)));
#ifdef BEER_FULL
    for (int once = 0; eligible && once < 1; ++once) {
        int2 r = int2(p);
#else
    [loop] for (int i = 0; eligible && i < 17; i++) {
        // Centre first, followed by the other eight half-resolution cells.
        int cell = i == 0 ? 4 : (i <= 4 ? i - 1 : i);
        int2 r = int2(p / SCALE) + int2(cell % 3, cell / 3) - 1;
        if (i >= 9) {
            // Only search the outer ring for holes. Never retry across a crease.
            if (!guided || (i == 9 && weight > 0.09)) break;
            r = int2(p / SCALE) + BEER_RING[clamp(i - 9, 0, 7)];
        }
#endif
#else
    float2 pixel = (p + 0.5) / SCALE - 0.5;
    int2 base = int2(floor(pixel));
    // Expand the denoised ray grid to the title's lighting footprint, rejecting
    // unrelated surfaces. The title supplies all pixels without a valid match.
    [unroll] for (int i = 0; i < 4; i++) {
        int2 r = base + int2(i & 1, i >> 1);
#endif
        if (any(r < 0) || any(r >= int2(fullSize / SCALE))) continue;
        float z = -linearZ[r];
        float4 guide = normal[r];
        float4 rr = filtered[r];
        float4 src = noisy[r];
        // The provider preserves destination alpha on filtered pixels.
        // Consume RGB only. A sparse tile can pass a noisy ray through
        // unchanged, in which case use the native reconstruction.
        float3 restored = rr.rgb * RADIANCE_UNIT;
        if (z <= 0 || src.a <= 0 || any(!isfinite(restored)) || any(restored < 0) ||
            any(restored > 65504.0) || all(rr.rgb == src.rgb)) continue;
#ifdef BEER_FULL
        direct = owners[r] != 0u;
        float k = direct ? 1.0 : 0.30;
        if (direct) restored = beerOwner(restored, src.rgb * RADIANCE_UNIT, localScale, g.z);
#elif defined(BEER_RAW)
        uint code = owners[r];
        uint sub = (code >> 24) & 3u;
        int2 owner = r * 2 + int2(sub & 1u, sub >> 1);
        float2 stepPx = owner - int2(p);
        float expected = inverse + dot(plane, stepPx);
        float there = rcp(z);
        float dn = dot(n, unpackNormal(guide.xy));
        float dr = abs(g.z - guide.z);
        if (abs(expected - there) > 0.025 * max(inverse, there) ||
            dn < 0.85 || dr > 0.15) continue;
        float dist2 = dot(stepPx, stepPx);
        float k = saturate((dn - 0.85) / 0.15) * saturate(1.0 - dr / 0.15)
                / (1.0 + dist2 * dist2);
        if (guided) {
            direct = dist2 == 0.0;
            if (direct) {
                // Only a real owner can restore a raw residual. Limit each
                // channel relative to the denoised signal and local history,
                // and fade the residual for broad lobes and history resets.
                restored = beerOwner(restored, src.rgb * RADIANCE_UNIT, localScale, g.z);
            } else {
                float reuse = beerReuse(here, view, n, g.z, beerPosition(owner, z),
                                        unpackNormal(guide.xy), guide.z, code, src.a);
                // Direction now supplies the sharp rejection. A softer spatial
                // falloff lets compatible rays fill gaps on a curved panel.
                k = reuse * saturate((dn - 0.85) / 0.15) * saturate(1.0 - dr / 0.15)
                    / (1.0 + dist2);
                if (!(k > 0.0)) continue;
                restored = beerTone(restored, localScale);
                float level = k * dot(restored, BEER_LUMA);
                if (level > peak) {
                    second = peak;
                    peak = level;
                    peakWeight = k;
                    brightest = k * restored;
                } else {
                    second = max(second, level);
                }
                accepted++;
            }
        }
#else
        float2 w = 1.0 - abs(pixel - r);
        float matchZ = saturate(1.0 - abs(z - g.w) / max(0.01, g.w * 0.015));
        float matchN = saturate(20.0 * (dot(n, unpackNormal(guide.xy)) - 0.95));
        float matchR = saturate(1.0 - 8.0 * abs(g.z - guide.z));
        float k = w.x * w.y * matchZ * matchN * matchR;
#endif
        sum += k * restored;
        weight += k;
        changed += k * dot(abs(rr.rgb - src.rgb), RADIANCE_UNIT / 3.0);
#if defined(BEER_RAW) && !defined(BEER_FULL)
        if (dist2 == 0.0) break;
#endif
    }
    // Fade only at low confidence, geometry edges and rough materials.
    // The native glossy-floor reconstruction keeps its mixed SSR/RT
    // weights where individual sky rays are exceptionally bright.
#ifdef BEER_RAW
    if (guided && !direct && accepted > 0) {
        // Bound an isolated bright contributor before inverting the average.
        if (accepted > 1 && peak > 0) {
            float ceiling = max(localScale / 9.0, max(second, dot(sum, BEER_LUMA) / weight));
            sum -= brightest * (1.0 - saturate(ceiling * peakWeight / peak));
        }
        sum = beerUntone(max(sum, 0.0) / weight, localScale) * weight;
    }
#endif
    float confidence = historyBlend * smoothstep(0.09, 0.42, weight);
    float3 candidate = sum / max(weight, 1.e-6);
#ifdef BEER_RAW
    if (!all(isfinite(candidate)) || any(candidate < 0) || any(candidate > 65504.0)) {
        confidence = 0;
        weight = 0;
        candidate = native;
    }
#endif
#if defined(GLASS)
    confidence *= 1.0 - smoothstep(0.06,0.16,g.z);
    // Sparse panes can mix in a bright neighbour as the camera moves.
    const float2 response = float2(0.10, 0.40);
#elif defined(WATER)
    confidence *= 1.0 - smoothstep(0.24,0.42,g.z);
    // Camera reprojection cannot follow wave motion. x / (1 + x*x)
    // peaks at 1/2, so the water correction stays within 10% of reference.
    const float2 response = float2(0.0, 0.20);
#elif defined(BEER_RAW)
    // Trust a verified owner more than a reconstructed neighbour. Retain
    // the native fallback for discontinuities and large radiance spikes.
    confidence *= guided ? 1.0 - smoothstep(0.065, 0.20, g.z)
                         : 1.0 - smoothstep(0.048, 0.12, g.z);
#ifdef BEER_ROUGH
    // A broad lobe gets a small denoised contribution even beyond the
    // glossy cutoff. Keep the original disagreement and validity gates.
    confidence += 0.32 * broadWeight(g.z) * historyBlend * smoothstep(0.09,0.42,weight);
#endif
    float2 response = !guided ? float2(0.20, 0.60) :
                      (direct ? float2(0.55, 1.0) : float2(0.35, 0.80));
#else
    // Opaque rays have a denser grid, true normals and title velocity. Allow
    // what the guided resolve allows a neighbour. "legacy" keeps the old limits.
    bool strict = beerView == 1;
    confidence *= strict ? 1.0 - smoothstep(0.048, 0.12, g.z)
                         : 1.0 - smoothstep(0.065, 0.20, g.z);
    float2 response = strict ? float2(0.20, 0.60) : float2(0.35, 0.80);
#endif
    // Full confidence through response.x, then a smooth rolloff. Weight
    // absolute RGB disagreement to catch colour shifts and use relative
    // units so HDR highlights have no fixed brightness ceiling.
    const float3 luma = float3(0.2126, 0.7152, 0.0722);
    float reference = max(dot(native, luma), 1.e-4);
    float disagreement = dot(abs(candidate - native), luma) / reference;
    float excess = max(disagreement - response.x, 0.0) / response.y;
    confidence *= rcp(1.0 + excess * excess);
    bool used = confidence > 0.001 && g.w > 0;
    float3 colour = used ? lerp(native, candidate, confidence) : native;
#ifdef BEER_DETAIL
    [branch] if (used && g.z < DETAIL_FADE.y) {
        float3 enhanced = detailResolve(int2(p),g,n,native,colour);
        if (all(isfinite(enhanced)) && all(enhanced >= 0) && all(enhanced <= 65504))
            colour = enhanced;
    }
#endif
#ifdef BEER_ROUGH
    [branch] if (eligible && broadWeight(g.z)>0) {
        float3 broad = broadResolve(p,g,n,plane,colour);
        if (all(isfinite(broad)) && all(broad >= 0) && all(broad <= 65504)) {
            used = used || any(broad != colour);
            colour = broad;
        }
    }
#endif
#if defined(BEER_RAW) && defined(AUDIT)
    // Inspect lighting inputs, before the game's BRDF and display mapping.
    uint2 q = p / SCALE;
    if (beerView == 2) colour = native;
    if (beerView == 3) colour = noisy[q].rgb * RADIANCE_UNIT;
    if (beerView == 4) colour = linearZ[q] < 0 ? filtered[q].rgb * RADIANCE_UNIT : 0;
    if (beerView == 5) colour = g.z * RADIANCE_UNIT;
    if (beerView == 6) colour = confidence * RADIANCE_UNIT;
    if (beerView == 7) {
#ifdef BEER_FULL
        colour = linearZ[q] < 0 && owners[q] != 0u ? RADIANCE_UNIT : 0;
#else
        uint subcell = (p.x & 1u) | ((p.y & 1u) << 1);
        colour = linearZ[q] < 0 && ((owners[q] >> 24) & 3u) == subcell ? RADIANCE_UNIT : 0;
#endif
    }
    if (beerView == 8) colour = log2(1.0 + noisy[q].w) * (RADIANCE_UNIT / 16.0);
    if (beerView == 9) colour = (0.5 + 0.5 * n) * RADIANCE_UNIT;
    if (beerView >= 2 && beerView <= 9) colour = all(isfinite(colour)) ? clamp(colour, 0.0, 65504.0) : 0;
#endif
#if defined(AUDIT) && !defined(BEER_ROUGH) && !defined(WATER) && !defined(GLASS)
    if (beerView >= 11) colour = saturate(amdView[p].rgb) * RADIANCE_UNIT;
#endif
    replacement[p] = float4(colour,1);
#ifdef AUDIT
    if (!any(p & 7u)) {
        audit[p >> 3] = float4(used ? changed / max(weight, 1.e-6) : -1.0,
                               dot(abs(colour-native),1.0/3.0),
                               dot(native,1.0/3.0),dot(colour,1.0/3.0));
    }
#endif
}
#endif
