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
    float reserved;
    float4 viewX;
    float4 viewY;
    float4 viewZ;
};

#ifdef GLASS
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

#ifndef RESOLVE
Texture2D<float3> radiance : register(t0);
Texture2D<float2> distances : register(t1);
Texture2D<uint> metadata : register(t2);
#if defined(WATER)
Texture2D<float> geometryDepth : register(t3);
Texture2D<float4> surface : register(t4);
#elif defined(GLASS)
Texture2D<uint2> pane : register(t3);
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

[numthreads(8, 8, 1)]
void main(uint2 p : SV_DispatchThreadID) {
    if (any(p >= fullSize)) return;
    geometry[p] = guides(p);
    if (any(p & (SCALE-1u))) return;
    uint2 r = p / SCALE;
    uint2 ray = p >> 1;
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
    float3 raw = radiance[ray];
    float2 uv = oct12(code);
    float4 s = guides(samplePixel);
    float3 n = unpackNormal(uv);
#if defined(WATER) || defined(GLASS)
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
    float2 previous = float2(dot(pos, previousXAxis),dot(pos, previousYAxis));
    float2 mv = previous * previousFocal * float2(0.5,-0.5) / max(-previousZ,0.01)
              + 0.5 - screen;
#ifdef WATER
    float3 f0 = 0.0204;
#else
    float3 f0 = 0.04;
#endif
#else
    float2 mv = velocity[samplePixel] / float2(fullSize);
    float3 encoded = saturate(reflectance[samplePixel].rgb);
    float3 q = encoded * encoded;
    float3 f0 = q * (2.0 - q);
#endif
    // Schlick approximation for the guide only. The game's lighting
    // pass still applies its original BRDF to unmodulated radiance.
    float3 view = -normalize(viewX.xyz*pos.x + viewY.xyz*pos.y + viewZ.xyz*pos.z);
    float grazing = 1.0 - saturate(dot(n, view));
    float3 specular = lerp(f0, 1.0, grazing*grazing*grazing*grazing*grazing);
    bool valid = traced(code,d) && z > 0.02 && z < 10000.0 &&
        abs(s.w - z) <= max(0.01, z * 0.02) &&
        dot(n, unpackNormal(s.xy)) > 0.90 && previousZ < -0.01 &&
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

float3 rgb9e5(uint b) {
    return float3(uint3(b, b >> 9, b >> 18) & 511u) * exp2(int(b >> 27) - 24);
}

[numthreads(8, 8, 1)]
void main(uint2 p : SV_DispatchThreadID) {
    if (any(p >= fullSize)) return;
    float4 g = geometry[p];
    float3 n = unpackNormal(g.xy);
    float3 native = rgb9e5(history[p]);
    float3 sum = 0;
    float weight = 0;
    float changed = 0;
    float2 pixel = (p + 0.5) / SCALE - 0.5;
    int2 base = int2(floor(pixel));
    // Expand the denoised ray grid to the title's lighting footprint, rejecting
    // unrelated surfaces. The title supplies all pixels without a valid match.
    [unroll] for (int i = 0; i < 4; i++) {
        int2 r = base + int2(i & 1, i >> 1);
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
        float2 w = 1.0 - abs(pixel - r);
        float matchZ = saturate(1.0 - abs(z - g.w) / max(0.01, g.w * 0.015));
        float matchN = saturate(20.0 * (dot(n, unpackNormal(guide.xy)) - 0.95));
        float matchR = saturate(1.0 - 8.0 * abs(g.z - guide.z));
        float k = w.x * w.y * matchZ * matchN * matchR;
        sum += k * restored;
        weight += k;
        changed += k * dot(abs(rr.rgb - src.rgb), RADIANCE_UNIT / 3.0);
    }
    // Fade only at low confidence, geometry edges and rough materials.
    // The native glossy-floor reconstruction keeps its mixed SSR/RT
    // weights where individual sky rays are exceptionally bright.
    float confidence = historyBlend * smoothstep(0.09, 0.42, weight);
    float3 candidate = sum / max(weight, 1.e-6);
#if defined(GLASS)
    confidence *= 1.0 - smoothstep(0.06,0.16,g.z);
    // Sparse panes can mix in a bright neighbour as the camera moves.
    const float2 response = float2(0.10, 0.40);
#elif defined(WATER)
    confidence *= 1.0 - smoothstep(0.24,0.42,g.z);
    // Camera reprojection cannot follow wave motion. x / (1 + x*x)
    // peaks at 1/2, so the water correction stays within 10% of reference.
    const float2 response = float2(0.0, 0.20);
#else
    confidence *= 1.0 - smoothstep(0.048,0.12,g.z);
    // Opaque rays have a denser grid and title velocity.
    const float2 response = float2(0.20, 0.60);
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
