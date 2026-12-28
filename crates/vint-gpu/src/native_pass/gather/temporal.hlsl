// SPDX-License-Identifier: GPL-3.0-or-later
// Adapted from Vodka Continued contributors, shaders/replace/
// 34fb51b8a0312e82.compute.hlsl, snapshot
// e8f9edcbbb180439e3b2f807ac14a781e6008c8b7f22565fff928b16fbdb3f19.
// VINT uses the original heap, table maps and per-view offsets. Integer
// masks, packed half-resolution input and material flags use UINT views.
#include "common.hlsl"

static const float3 LUMA_WEIGHTS = float3(0.212500006f, 0.715399981f, 0.0720999986f);

// Match the translated shader's rounded Y-squared term. A dot3 may contract
// different components and feed one-bit differences into next frame.
float3 temporal_normal(float3 rgb)
{
    uint3 n8 = uint3(255.0f * rgb);
    uint n24 = n8.x | (n8.y << 8u) | (n8.z << 16u);
    float2 e = mad(0.000488400517f, float2(n24 & 4095u, (n24 >> 12u) & 4095u), -1.0f);
    float z = 1.0f - abs(e.x) - abs(e.y);
    float fold = saturate(-z);
    float2 n = e + select(e >= 0.0f, -fold, fold);
    float norm2 = mad(z, z, mad(n.x, n.x, n.y * n.y));
    float inv = rsqrt(norm2);
    float3 normal = float3(n, z);
    return select(normal == 0.0f, 0.0f, normal * inv);
}

float3 temporal_direction(float3 d)
{
    float len2 = mad(d.z, d.z, mad(d.x, d.x, d.y * d.y));
    return select(d == 0.0f, 0.0f, d * rsqrt(len2));
}

float2 encode_oct_unorm(float3 n)
{
    float invL1 = 1.0f / (abs(n.x) + abs(n.y) + abs(n.z));
    float2 oct = n.xy * invL1;
    float negZ = saturate(select(n.z == 0.0f, 0.0f, -n.z * invL1));
    float2 folded = mad(n.xy, invL1, select(oct >= 0.0f, negZ, -negZ));
    return mad(folded, 0.5f, 0.5f);
}

// The original combines R with the rounded G product, then adds B.
// Keep the previous color's mul-sub fused with the current contribution.
// These FMads match the original's ordinary DXIL operations. Propagating
// "precise" into them can round the products separately on some GPUs.
float tonemap_reciprocal(float3 c, float s)
{
    float luma = mad(c.z, LUMA_WEIGHTS.z,
        mad(c.x, LUMA_WEIGHTS.x, c.y * LUMA_WEIGHTS.y));
    float denom = mad(s, luma, 1.0f);
    return 1.0f / denom;
}

float3 tonemap_fwd(float3 c, float s)
{
    float3 result = c * tonemap_reciprocal(c, s);
    return result;
}

float3 tonemap_blend(float3 current, float3 previous, float s, float amount)
{
    float3 delta = mad(previous, tonemap_reciprocal(previous, s), -current);
    float3 result = mad(delta, amount, current);
    return result;
}

float3 tonemap_inv(float3 c, float s)
{
    return tonemap_fwd(c, -s);
}

// The control accumulates colors in z,w,y,x gather order. An ordinary
// dot can change a previous-frame value at a fractional pixel boundary.
float ordered_taps(float4 v, float4 w)
{
    // The zero guard also forces the z product to round before the
    // first FMA. Swapping its multiplicands with w can change a ULP.
    float sum = select((v.z == 0.0f) | (w.z == 0.0f), 0.0f, v.z * w.z);
    sum = mad(v.w, w.w, sum);
    sum = mad(v.y, w.y, sum);
    sum = mad(v.x, w.x, sum);
    return sum;
}

float3 weighted_gather_rgb(float4 w, float4 gR, float4 gG, float4 gB)
{
    bool4 pos = (w > 0.0f);
    return float3(
        ordered_taps(select(pos, gR, 0.0f), w),
        ordered_taps(select(pos, gG, 0.0f), w),
        ordered_taps(select(pos, gB, 0.0f), w));
}

// Bilateral rejection, confidence and history lengths accumulate in a
// different order from color, before the weights are normalized.
float bilateral_sum(float4 scale, float4 value)
{
    float sum = select((scale.w == 0.0f) | (value.w == 0.0f), 0.0f, scale.w * value.w);
    sum = mad(scale.z, value.z, sum);
    sum = mad(scale.x, value.x, sum);
    sum = mad(scale.y, value.y, sum);
    return sum;
}

// The translator corrects the reciprocal before normalizing bilateral
// weights. A single residual step recovers the low bit for clipped taps.
float reciprocal_sum(float s)
{
    float inv = 1.0f / s;
    float residual = mad(-s, inv, 1.0f);
    float corrected = mad(inv, residual, inv);
    return corrected;
}

#ifdef VINT_HUSTLER_STABILITY
// Adapted from Macko/hustler-amd beta-8 (651340dc), young_light.rs,
// Tempo 0.6.2 by sethwololo, GPL-3.0-or-later. Use opposing pairs so
// depth slopes survive while samples across a discontinuity drop out.
static const int2 YOUNG_PAIRS[8] = {
    int2(1, 0), int2(0, 1), int2(2, 2), int2(-2, 2),
    int2(4, 1), int2(-1, 4), int2(3, -4), int2(5, 3)
};

float3 probe_signal(float3 c, bool rough, float scale, out float weight)
{
    if (rough)
    {
        float brightness = mad(0.0722f, c.z, mad(0.7152f, c.y, 0.2126f * c.x));
        weight = (brightness > 0.0f) ? 1.0f : 0.0f;
        return c * (1.0f / mad(scale, brightness, 1.0f));
    }
    weight = 1.0f;
    return select(c > 1.0f, sqrt(c), c);
}

// Return diffuse in linear space, rough specular under the history curve.
// There is no specular sample at a black pixel. Diffuse black is valid.
float3 young_probe(Texture2D<float4> depths, Texture2D<float4> light,
    int2 pix, float depth, float cameraY, float exposure, float3 current,
    bool rough, float scale)
{
    float tolerance = ((cameraY + 1.0f) - depth) * 0.003f;
    float weight;
    float3 sum = probe_signal(current, rough, scale, weight);
    [unroll]
    for (uint i = 0u; i < 8u; ++i)
    {
        int3 a = int3(pix + YOUNG_PAIRS[i], 0);
        int3 b = int3(pix - YOUNG_PAIRS[i], 0);
        float error = (depths.Load(a).x + depths.Load(b).x) - (depth + depth);
        float pairWeight = (error * error < tolerance * tolerance) ? 1.0f : 0.0f;
        float wa, wb;
        float3 ca = probe_signal(light.Load(a).xyz * exposure, rough, scale, wa);
        float3 cb = probe_signal(light.Load(b).xyz * exposure, rough, scale, wb);
        if (rough)
        {
            wa *= pairWeight;
            wb *= pairWeight;
            weight = (weight + wa) + wb;
            sum = mad(wb, cb, mad(wa, ca, sum));
        }
        else
        {
            weight = mad(2.0f, pairWeight, weight);
            sum = mad(pairWeight, ca + cb, sum);
        }
    }
    float3 mean = sum * (1.0f / max(weight, 0.001f));
    return rough ? mean : max(mean, mean * mean);
}
#endif

[WaveSize(32)]
[numthreads(8, 4, 1)]
void main(uint3 dtid : SV_DispatchThreadID)
{
    const uint cbMain = entry(ud[1].y, 28u);
    const uint cbTile = entry(ud[1].x, 123u);
    const uint cbPrevVP = entry(ud[1].y, 27u);
    const uint cbTonemap = entry(ud[1].x, 120u);
    const uint camBufEntry = entry(ud[1].y, 0u);
    ByteAddressBuffer camBuf = ResourceDescriptorHeap[rawSlot(camBufEntry)];
    const uint expBufEntry = entry(ud[1].x, 23u);
    ByteAddressBuffer expBuf = ResourceDescriptorHeap[rawSlot(expBufEntry)];
    const uint prevExpBufEntry = entry(ud[1].x, 38u);
    ByteAddressBuffer prevExpBuf = ResourceDescriptorHeap[rawSlot(prevExpBufEntry)];
    Texture2D<float4> depthTex = ResourceDescriptorHeap[slot(ud[1].x, 86u)];
    Texture2D<uint4> tileMaskTex = ResourceDescriptorHeap[slot(ud[1].x, 56u)];
    Texture2D<float4> gbufNormTex = ResourceDescriptorHeap[slot(ud[1].y, 2u)];
    Texture2D<uint4> gbufRoughTex = ResourceDescriptorHeap[slot(ud[1].y, 6u)];
    Texture2D<float4> curDiffTex = ResourceDescriptorHeap[slot(ud[1].y, 15u)];
    Texture2D<uint4> gbufMatTex = ResourceDescriptorHeap[slot(ud[1].x, 58u)];
    Texture2D<float4> mvTex = ResourceDescriptorHeap[slot(ud[1].x, 65u)];
    Texture2D<float4> prevDepthTex = ResourceDescriptorHeap[slot(ud[1].y, 1u)];
    Texture2D<float4> prevNormTex = ResourceDescriptorHeap[slot(ud[1].y, 14u)];
    Texture2D<float4> prevMetaTex = ResourceDescriptorHeap[slot(ud[1].y, 4u)];
    Texture2D<float4> prevDiffTex = ResourceDescriptorHeap[slot(ud[1].y, 9u)];
    Texture2D<float4> halfDepthAoTex = ResourceDescriptorHeap[slot(ud[1].y, 7u)];
    Texture2D<uint4> giFlagsTex = ResourceDescriptorHeap[slot(ud[1].y, 8u)];
    Texture2D<float4> expLutTex = ResourceDescriptorHeap[slot(ud[1].x, 80u)];
    Texture2D<float4> curSpecTex = ResourceDescriptorHeap[slot(ud[1].y, 11u)];
    Texture2D<float4> prevSpecTex = ResourceDescriptorHeap[slot(ud[1].y, 5u)];
    Texture2D<float4> curTransTex = ResourceDescriptorHeap[slot(ud[1].y, 3u)];
    Texture2D<float4> prevTransTex = ResourceDescriptorHeap[slot(ud[1].y, 13u)];
    Texture2D<uint4> curHalfTex = ResourceDescriptorHeap[slot(ud[1].y, 12u)];
    Texture2D<uint4> prevHalfTex = ResourceDescriptorHeap[slot(ud[1].y, 10u)];
    RWTexture2D<float4> uavTab1_512 = ResourceDescriptorHeap[slot(ud[1].y, 16u)];
    RWTexture2D<float4> uavTab1_544 = ResourceDescriptorHeap[slot(ud[1].y, 17u)];
    RWTexture2D<float4> uavTab1_576 = ResourceDescriptorHeap[slot(ud[1].y, 18u)];
    RWTexture2D<float4> uavTab1_608 = ResourceDescriptorHeap[slot(ud[1].y, 19u)];
    RWTexture2D<float4> uavTab1_640 = ResourceDescriptorHeap[slot(ud[1].y, 20u)];
    RWTexture2D<float4> uavTab1_672 = ResourceDescriptorHeap[slot(ud[1].y, 21u)];
    RWTexture2D<float4> uavTab1_704 = ResourceDescriptorHeap[slot(ud[1].y, 22u)];
    RWTexture2D<float4> uavTab1_736 = ResourceDescriptorHeap[slot(ud[1].y, 23u)];
    RWTexture2D<float4> uavTab1_768 = ResourceDescriptorHeap[slot(ud[1].y, 24u)];
    RWTexture2D<float4> uavTab1_800 = ResourceDescriptorHeap[slot(ud[1].y, 25u)];
    RWTexture2D<float4> uavTab1_832 = ResourceDescriptorHeap[slot(ud[1].y, 26u)];

    const uint2 pix = dtid.xy;
    const float2 pixF = float2(pix);

    // 1. Load main CBV and screen-bounds early-out.
    float4 screenParams = asfloat(constants(cbMain, 1u));
    float2 maxCoord = screenParams.xy - 1.0f;
    if ((pixF.x > maxCoord.x) | (pixF.y > maxCoord.y))
    {
        return;
    }

    uint4 cbMain32 = constants(cbMain, 2u);
    const uint enableReproj = cbMain32.x;
    const uint packFlag     = cbMain32.w;

    const uint camBias = bias(camBufEntry);

    // 2. Depth == 0 or optional 16x16 tile skip mask -> unified early clear.
    float depth = depthTex.Load(int3(pix, 0)).x;
    bool doClear = (depth == 0.0f);
    if (!doClear)
    {
        uint2 tileEnable = constants(cbTile, 157u).zw; // +2512 .zw
        if ((tileEnable.x != 0u) & (tileEnable.y != 0u))
        {
            doClear = (tileMaskTex.Load(int3(pix >> 4u, 0)).x != 0u);
        }
    }

    if (doClear)
    {
        if (packFlag != 0u)
        {
            RWTexture2D<float4> outDiffP = uavTab1_736;
            RWTexture2D<float4> outSpecP = uavTab1_640;
            outDiffP[pix] = 0.0f;
            outSpecP[pix] = 0.0f;
        }
        else
        {
            RWTexture2D<float4> outDiffU = uavTab1_704;
            RWTexture2D<float4> outSpecU = uavTab1_672;
            outDiffU[pix] = 0.0f;
            outSpecU[pix] = 0.0f;
        }

        float clearDepth = asfloat(camBuf.Load(raw_off(camBias, 56u)));
        RWTexture2D<float4> outLinearDepth = uavTab1_512;
        RWTexture2D<float4> outNormalOct   = uavTab1_576;
        outLinearDepth[pix] = clearDepth.xxxx;
        outNormalOct[pix]   = 0.0f;
        return;
    }

    // 3. Normalized screen coordinates.
    const float2 uv = saturate((pixF + 0.5f) * screenParams.zw);

    // 4. Load current G-buffer, exposure, camera basis, and motion vector.
    float2 expCur = asfloat(expBuf.Load2(raw_off(bias(expBufEntry), 0u)));

    float3 normRGB   = gbufNormTex.Load(int3(pix, 0)).xyz;
    uint   roughWord = gbufRoughTex.Load(int3(pix, 0)).x;
    uint   matFlags  = gbufMatTex.Load(int3(pix, 0)).y;
    float3 curDiff   = curDiffTex.Load(int3(pix, 0)).xyz * expCur.x;
    float2 mv        = mvTex.SampleLevel(s0, uv, 0.0f).xy;

    float4 cam8    = asfloat(camBuf.Load4(raw_off(camBias, 8u)));
    float4 cam24   = asfloat(camBuf.Load4(raw_off(camBias, 24u)));
    float3 cam40   = asfloat(camBuf.Load3(raw_off(camBias, 40u)));
    float2 mvScale = asfloat(camBuf.Load2(raw_off(camBias, 76u)));

    // Decode 24-bit packed 12+12 octahedral normal.
    float3 N = temporal_normal(normRGB);

    // Decode roughness and material surface class (branchless).
    uint roughBits3 = (roughWord >> 4u) & 7u;
    uint roughBits4 = roughWord & 15u;
    bool roughBit7  = ((roughWord >> 7u) & 1u) != 0u;
    float rough3 = (float)roughBits3 * 0.142857149f;
    float rough4 = select(roughBits4 == 0u, 0.0f, (float)roughBits4 * 0.0666666701f);

    uint matId3 = matFlags & 7u;
    uint matId2 = matFlags & 3u;
    bool isMat1 = (matId2 == 1u);
    bool isMat2 = (matId3 == 2u);
    bool isMat1Or2 = isMat1 | isMat2;
    uint surfaceClass = select(isMat1, 1u,
        select(isMat2, 2u,
        select((matId3 == 3u) | ((matFlags & 64u) != 0u), 3u, 0u)));

    // Reconstruct linear depth and view/world-relative position.
    float2 ndc = float2(mad(uv.x, 2.0f, -1.0f), mad(uv.y, -2.0f, 1.0f));
    float linearZ = cam8.x / ((cam8.y + 1.0f) - depth);
    float3 rayDir = reconstruct_ray(ndc, cam8, cam24, cam40);
    float3 pos = rayDir * linearZ;

    // Reprojected UV and gather coordinates.
    float2 prevUV = mad(mvScale, mv, uv);
    float2 prevPixF = mad(screenParams.xy, prevUV, -0.5f);
    float2 gatherUV = (floor(prevPixF) + 1.0f) * screenParams.zw;

    // 5. Temporal reprojection and diffuse GI accumulation.
    float4 reprojW = 0.0f;
    float3 diffOut = curDiff;
    float  blendFactor = 0.0f;
    float  specHistFactor = 1.0f;
    int    effHistCount = 1;
    float  negMaxPrevDepth = asfloat(0x80000000u);
    float  prevExp = 0.0f;

    bool reprojInBounds = (enableReproj != 0u) &
        (abs(mad(prevUV.x, 2.0f, -1.0f)) < 1.0f) &
        (abs(mad(prevUV.y, -2.0f, 1.0f)) < 1.0f);

    if (reprojInBounds)
    {
        float4 gPrevDepth = abs(prevDepthTex.GatherRed(s0, gatherUV));
        float4 gPrevNormX = prevNormTex.GatherRed(s0, gatherUV);
        float4 gPrevNormY = prevNormTex.GatherGreen(s0, gatherUV);
        uint4  gPrevMeta  = asuint(prevMetaTex.GatherRed(s0, gatherUV));

        // Reproject current position through previous view-projection to gauge parallax speed.
        float4 r0 = asfloat(constants(cbPrevVP, 26u));
        float4 r1 = asfloat(constants(cbPrevVP, 27u));
        float4 r2 = asfloat(constants(cbPrevVP, 28u));
        float4 r3 = asfloat(constants(cbPrevVP, 29u));

        float3 clipXYW = pos.x * r0.xyw + pos.y * r1.xyw + pos.z * r2.xyw + r3.xyw;
        float2 clipNdc = clipXYW.xy / clipXYW.z;
        float du = mad(-0.5f, clipNdc.x, prevUV.x - 0.5f);
        float dv = prevUV.y - mad(clipNdc.y, -0.5f, 0.5f);
        float uvDiff = sqrt(du * du + dv * dv);
        float motionFactor = saturate(999.999939f * uvDiff);
        float normalMotionTerm = saturate(250.0f * uvDiff);

        float maxPrevDepth = max(max(gPrevDepth.w, gPrevDepth.z), max(gPrevDepth.x, gPrevDepth.y));
        negMaxPrevDepth = -maxPrevDepth;

        float2 cbMain256 = asfloat(constants(cbMain, 16u).zw); // +256 .zw
        float  depthRejSlow = asfloat(constants(cbMain, 7u).w); // +112 .w
        float  depthRejScale = select(motionFactor > 0.5f, cbMain256.x, depthRejSlow);
        float  depthBias = cbMain256.y;

        uint3 cbMain128 = constants(cbMain, 8u).yzw; // +128 .yzw
        int   maxHistA = asint(cbMain128.x);
        int   maxHistB = asint(cbMain128.y);
        float normalRejParam = asfloat(cbMain128.z);

        // Vectorized 4-tap bilateral reprojection weights (Gather order: .w=(0,0), .z=(1,0), .x=(0,1), .y=(1,1)).
        int2 basePos = int2(prevPixF);
        int2 maxCoordI = int2(maxCoord);
        bool x0Ok = (basePos.x >= 0) & (basePos.x < maxCoordI.x);
        bool x1Ok = ((basePos.x + 1) >= 0) & ((basePos.x + 1) < maxCoordI.x);
        bool y0Ok = (basePos.y >= 0) & (basePos.y < maxCoordI.y);
        bool y1Ok = ((basePos.y + 1) >= 0) & ((basePos.y + 1) < maxCoordI.y);
        bool4 tapValid = and(bool4(x0Ok & y1Ok, x1Ok & y1Ok, x1Ok & y0Ok, x0Ok & y0Ok), (gPrevDepth != 0.0f));

        float invSafeZ = 1.0f / max(9.99999975e-06f, linearZ);
        float4 dz = gPrevDepth - linearZ;
        float4 relDz = min(abs(dz), abs(dz + depthBias)) * invSafeZ;
        uint4  tapClass = gPrevMeta >> 6u;
        float4 tapRough2 = (float4)((gPrevMeta >> 4u) & 3u) * 0.333333343f;
        float4 tapHist = (float4)(gPrevMeta & 15u);

        float4 disocc = select(tapClass == surfaceClass, saturate(relDz * depthRejScale), 1.0f);
        float accNormalConf = 0.0f;

        if (normalRejParam > 0.0f)
        {
            float4 ex = mad(gPrevNormX, 2.0f, -1.0f);
            float4 ey = mad(gPrevNormY, 2.0f, -1.0f);
            float4 nz = 1.0f - abs(ex) - abs(ey);
            float4 t  = saturate(-nz);
            float4 ox = ex + select(ex >= 0.0f, -t, t);
            float4 oy = ey + select(ey >= 0.0f, -t, t);
            float4 invL = rsqrt(ox * ox + oy * oy + nz * nz);
            float4 ndot = (ox * N.x + oy * N.y + nz * N.z) * invL;
            disocc = select(ndot < 0.75f, 1.0f, disocc);

            float normalMotionScale = normalRejParam * normalMotionTerm;
            float4 nConf = select(tapValid, saturate(100.0f * ((0.00999999978f - normalMotionScale) + ndot)), 0.0f);
            float maxNConf = max(max(nConf.x, nConf.y), max(nConf.z, nConf.w));
            accNormalConf = select((surfaceClass - 1u) < 2u, maxNConf, select(any(tapValid), 1.0f, 0.0f));
        }

        float2 f = frac(prevPixF);
        float2 omf = 1.0f - f;
        float4 bilinW = float4(omf.x * f.y, f.x * f.y, f.x * omf.y, omf.x * omf.y);
        float4 acceptance = select(tapValid, 1.0f - disocc, 0.0f);
        // These zero guards keep rounded products separate from the
        // following FMads on sloped surfaces and partial history taps.
        float4 rawW = select(acceptance == 0.0f, 0.0f, bilinW * acceptance);
        float wSum = bilateral_sum(bilinW, acceptance);
        // A valid projection with no accepted history still performs
        // the perceptual round trip before storing HDR diffuse GI.
        float3 curComp = select(curDiff > 1.0f, sqrt(curDiff), curDiff);
        float3 blended = curComp;
        if (wSum > 0.0f)
        {
            float invWSum = reciprocal_sum(wSum);
            reprojW = select(rawW == 0.0f, 0.0f, rawW * invWSum);

            float histSum = bilateral_sum(rawW, tapHist);
            int histCount = (int)mad(histSum, invWSum, 0.5f) + 1;

            float4 depthPenalty = mad(-0.5f * saturate(64.0f * relDz), motionFactor, 1.0f);
            float reprojConf = (bilateral_sum(rawW, depthPenalty) * invWSum) * accNormalConf;

            // Load previous exposure, previous diffuse history, and half-res bilateral AO.
            prevExp = asfloat(prevExpBuf.Load(raw_off(bias(prevExpBufEntry), 0u)));

            float4 gDiffR = prevDiffTex.GatherRed(s1, gatherUV);
            float4 gDiffG = prevDiffTex.GatherGreen(s1, gatherUV);
            float4 gDiffB = prevDiffTex.GatherBlue(s1, gatherUV);
            float3 prevDiff = weighted_gather_rgb(reprojW, gDiffR, gDiffG, gDiffB) * prevExp;

            float3 cbMain512 = asfloat(constants(cbMain, 32u).xyz);
            float  useRoughDisocc = asfloat(constants(cbMain, 13u).w); // +208 .w
            float  specHistScale  = asfloat(constants(cbMain, 30u).z); // +480 .z

            float conf = reprojConf;
            if (((matFlags & 23u) != 3u) & (useRoughDisocc > 0.0f) & !roughBit7 & (matId3 != 5u))
            {
                float4 gHalfZ = halfDepthAoTex.GatherGreen(s1, uv);
                float2 halfF = frac(mad(cbMain512.xy, uv, -0.5f));
                float2 halfOmf = 1.0f - halfF;
                float invSafeZ2 = 1.0f / max(0.00100000005f, linearZ);

                float4 halfPass = select(abs(gHalfZ - linearZ) * invSafeZ2 < 0.0500000007f, 1.0f, 0.0f);
                float4 hw = halfPass * float4(
                    halfF.y * halfOmf.x,
                    halfF.x * halfF.y,
                    halfF.x * halfOmf.y,
                    halfOmf.x * halfOmf.y);

                float halfAo = 1.0f;
                if (any(hw > 0.0f))
                {
                    float4 gHalfAo = halfDepthAoTex.GatherRed(s1, uv);
                    halfAo = dot(gHalfAo, hw) / (hw.x + hw.y + hw.z + hw.w);
                }

                float ao1 = saturate(halfAo);
                float ao2 = ao1 * ao1;
                float ao4 = ao2 * ao2;
                float prevRough2 = dot(reprojW, tapRough2);
                float2 cbMain176 = asfloat(constants(cbMain, 11u).zw); // +176 .zw
                float invDenom = 1.0f / (cbMain176.x - cbMain176.y);
                invDenom = select(isinf(invDenom), abs(invDenom), invDenom);
                float roughRamp = saturate((abs(rough3 - prevRough2) - cbMain176.y) * invDenom);
                float roughMod = mad(cbMain512.z, rough3 - 1.0f, 1.0f);
                conf = (reprojConf * ao4) * roughRamp * roughMod;
            }

            float2 cbMain400 = asfloat(constants(cbMain, 25u).xy);
            float roughMod4 = select(isMat1Or2 & (cbMain400.x > 0.0f), mad(cbMain400.y, 1.0f - rough4, rough4), rough4);

            specHistFactor = specHistScale * roughMod4;
            float historyLimit = ((16.0f * conf) * roughMod4) * specHistScale;
            effHistCount = min((int)max(1.0f, historyLimit), histCount);
            int clampedHist = min(select(isMat1Or2, maxHistB, maxHistA), effHistCount);
            blendFactor = 1.0f - (1.0f / (float)clampedHist);

            // Perceptually compressed HDR temporal blend for diffuse GI.
#ifdef VINT_HUSTLER_STABILITY
            [branch] if ((clampedHist > 1) & (clampedHist < 8))
            {
                float3 spatial = young_probe(depthTex, curDiffTex, int2(pix), depth,
                    cam8.y, expCur.x, curDiff, false, 0.0f);
                curComp = select(spatial > 1.0f, sqrt(spatial), spatial);
            }
#endif
            float3 prevComp = select(prevDiff > 1.0f, sqrt(prevDiff), prevDiff);
            blended = mad(prevComp - curComp, blendFactor, curComp);
        }
        diffOut = select(blended > 1.0f, blended * blended, blended);
    }

    // 6. Store diffuse GI, signed linear depth, octahedral normal, and packed history metadata.
#ifdef VINT_HUSTLER_STABILITY
    [branch] if (blendFactor == 0.0f)
    {
        diffOut = young_probe(depthTex, curDiffTex, int2(pix), depth,
            cam8.y, expCur.x, curDiff, false, 0.0f);
    }
#endif
    float3 diffFinal = diffOut * expCur.y;
    uint giFlags = giFlagsTex.Load(int3(pix, 0)).y;
    bool hasSpec  = ((giFlags >> 2u) & 1u) != 0u;
    bool hasTrans = (giFlags & 8u) != 0u;

    if (packFlag != 0u)
    {
        RWTexture2D<float4> outDiffP = uavTab1_736;
        outDiffP[pix] = asfloat(pack_rgb9e5(diffFinal)).xxxx;
    }
    else
    {
        RWTexture2D<float4> outDiffU = uavTab1_704;
        outDiffU[pix] = float4(diffFinal, 0.0f);
    }

    RWTexture2D<float4> outLinearDepth = uavTab1_512;
    RWTexture2D<float4> outMeta        = uavTab1_544;
    RWTexture2D<float4> outNormalOct   = uavTab1_576;

    outLinearDepth[pix] = select(hasSpec, -linearZ, linearZ).xxxx;
    outNormalOct[pix]   = float4(encode_oct_unorm(N), 0.0f, 0.0f);

    uint rough2Packed = (uint)(0.428571463f * (float)roughBits3);
    uint metaWord = (surfaceClass << 6u) | (rough2Packed << 4u) | (uint)min(15, effHistCount);
    outMeta[pix] = asfloat(metaWord).xxxx;

    // Lazily compute shared tonemap parameters and view-ray alignment only when needed.
    uint packSpecFlag = constants(cbTonemap, 42u).x;

    float tonemapScale = 0.0f;
    float viewAlign = 0.0f;
    if (hasSpec | (hasTrans & (blendFactor > 0.0f)))
    {
        tonemapScale = asfloat(constants(cbTonemap, 9u).x) * expLutTex.Load(int3(0, 0, 0)).x;

        if (blendFactor > 0.0f)
        {
            float3 pr0 = asfloat(constants(cbMain, 21u).xyz);
            float3 pr1 = asfloat(constants(cbMain, 22u).xyz);
            float3 pr2 = asfloat(constants(cbMain, 23u).xyz);
            float2 prevNdc = float2(mad(prevUV.x, 2.0f, -1.0f), mad(prevUV.y, -2.0f, 1.0f));
            float3 prevRay = float3(
                mad(pr0.x, prevNdc.x, mad(pr0.y, prevNdc.y, pr0.z)),
                mad(pr1.x, prevNdc.x, mad(pr1.y, prevNdc.y, pr1.z)),
                mad(pr2.x, prevNdc.x, mad(pr2.y, prevNdc.y, pr2.z)));
            // Current and prior rays accumulate X and Y in opposite orders.
            float3 prevDir = temporal_direction(prevRay * negMaxPrevDepth);
            float3 curDir  = temporal_direction(pos.yxz).yxz;
            float alignment = mad(-curDir.z, prevDir.z,
                mad(-curDir.x, prevDir.x, -curDir.y * prevDir.y));
            // Round the dot before subtracting the cutoff. The final ramp
            // already saturates outside [0, 1].
            viewAlign = saturate((saturate(alignment) - 0.995000005f) * 200.000198f);
        }
    }

    // 7. Specular GI temporal accumulation.
    if (hasSpec)
    {
        float3 curSpec = curSpecTex.Load(int3(pix, 0)).xyz * expCur.x;
        float3 tmSpec  = tonemap_fwd(curSpec, tonemapScale);
#ifdef VINT_HUSTLER_STABILITY
        [branch] if (((blendFactor * specHistFactor) * viewAlign) < 0.875f)
        {
            tmSpec = young_probe(depthTex, curSpecTex, int2(pix), depth,
                cam8.y, expCur.x, curSpec, true, tonemapScale);
        }
#endif

        if (blendFactor > 0.0f)
        {
            float4 gSpecR = prevSpecTex.GatherRed(s1, gatherUV);
            float4 gSpecG = prevSpecTex.GatherGreen(s1, gatherUV);
            float4 gSpecB = prevSpecTex.GatherBlue(s1, gatherUV);
            float3 prevSpec = weighted_gather_rgb(reprojW, gSpecR, gSpecG, gSpecB) * prevExp;
            tmSpec = tonemap_blend(tmSpec, prevSpec, tonemapScale, (blendFactor * specHistFactor) * viewAlign);
        }

        float3 specFinal = tonemap_inv(tmSpec, tonemapScale) * expCur.y;

        if (packSpecFlag != 0u)
        {
            RWTexture2D<float4> outSpec2P = uavTab1_608;
            outSpec2P[pix] = asfloat(pack_rgb9e5(specFinal)).xxxx;
        }
        else
        {
            RWTexture2D<float4> outSpec2U = uavTab1_800;
            outSpec2U[pix] = float4(specFinal, 0.0f);
        }

        RWTexture2D<float4> outSpecAlways = uavTab1_768;
        outSpecAlways[pix] = float4(specFinal, 0.0f);
    }

    // 8. Secondary specular / translucent GI temporal accumulation.
    float3 transFinal = 0.0f;
    if (hasTrans)
    {
        float3 transVal = curTransTex.Load(int3(pix, 0)).xyz * expCur.x;

        if (blendFactor > 0.0f)
        {
            float4 gTR = prevTransTex.GatherRed(s1, gatherUV);
            float4 gTG = prevTransTex.GatherGreen(s1, gatherUV);
            float4 gTB = prevTransTex.GatherBlue(s1, gatherUV);
            float4 tw = select((gTR + gTG + gTB) > 0.0f, reprojW, 0.0f);
            // The control adds the two masked pairs independently.
            float twSum = mad(float(tw.w > 0.0f), tw.w, tw.z)
                        + mad(float(tw.x > 0.0f), tw.x, tw.y);
            // Even if no transmission tap survives, the control performs
            // the tonemap round trip whenever reprojection is active.
            float3 tmTrans = tonemap_fwd(transVal, tonemapScale);
            if (twSum > 0.0f)
            {
                float3 prevTransRaw = weighted_gather_rgb(tw, gTR, gTG, gTB) * (1.0f / twSum);
                if (any(prevTransRaw > 0.0f))
                {
                    tmTrans = tonemap_blend(tmTrans, prevTransRaw * prevExp, tonemapScale, (blendFactor * specHistFactor) * viewAlign);
                }
            }
            transVal = tonemap_inv(tmTrans, tonemapScale);
        }

        transFinal = transVal * expCur.y;
    }

    if (packSpecFlag != 0u)
    {
        RWTexture2D<float4> outSpecP = uavTab1_640;
        outSpecP[pix] = select(hasTrans, asfloat(pack_rgb9e5(transFinal)).xxxx, 0.0f);
    }
    else
    {
        RWTexture2D<float4> outSpecU = uavTab1_672;
        outSpecU[pix] = float4(transFinal, 0.0f);
    }

    // 9. Half-resolution 6-5-5 temporal accumulation (even pixels only).
    if (((pix.x | pix.y) & 1u) == 0u)
    {
        uint2 halfPix = pix >> 1u;
        uint cur16 = curHalfTex.Load(int3(halfPix, 0)).x;
        float3 c = float3(
            saturate((float)(cur16 & 63u) * 0.0158730168f),
            saturate((float)((cur16 >> 6u) & 31u) * 0.0322580636f),
            saturate((float)((cur16 >> 11u) & 31u) * 0.0322580636f));

        if ((saturate(prevUV.x) == prevUV.x) & (saturate(prevUV.y) == prevUV.y))
        {
            uint2 prevHalfPix = uint2(round(prevPixF * 0.5f));
            uint prev16 = prevHalfTex.Load(int3(prevHalfPix, 0)).x;
            float3 p = float3(
                saturate((float)(prev16 & 63u) * 0.0158730168f),
                saturate((float)((prev16 >> 6u) & 31u) * 0.0322580636f),
                saturate((float)((prev16 >> 11u) & 31u) * 0.0322580636f));
            c = lerp(c, p, blendFactor);
        }

        uint p0 = (uint)(63.0f * saturate(c.x));
        uint p1 = (uint)(31.0f * saturate(c.y));
        uint p2 = (uint)(31.0f * saturate(c.z));
        uint packed16 = p0 | (p1 << 6u) | (p2 << 11u);

        RWTexture2D<float4> outHalfTex = uavTab1_832;
        outHalfTex[halfPix] = asfloat(packed16).xxxx;
    }
}
