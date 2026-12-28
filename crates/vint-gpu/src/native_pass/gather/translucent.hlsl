// SPDX-License-Identifier: GPL-3.0-or-later
// Adapted from Vodka Continued contributors, shaders/replace/ (snapshot
// e8f9edcbbb180439e3b2f807ac14a781e6008c8b7f22565fff928b16fbdb3f19).
// VINT uses the original eight user words and the translated view tables.
// 940c2635dc1312f4.compute.hlsl
#include "common.hlsl"

static const float THREE_BY_PI = 0.954929531f;

[WaveSize(32)]
[numthreads(8, 4, 1)]
void main(uint3 gid : SV_GroupID, uint3 gtid : SV_GroupThreadID)
{
    const uint cbMain = entry(ud[1].y, 18u);
    const uint cbTile = entry(ud[1].x, 123u);
    const uint cbCam = entry(ud[1].y, 17u);
    const uint camBufEntry = entry(ud[1].y, 3u);
    ByteAddressBuffer camBuf = ResourceDescriptorHeap[rawSlot(camBufEntry)];
    const uint giBufEntry = entry(ud[1].x, 28u);
    ByteAddressBuffer giBuf = ResourceDescriptorHeap[rawSlot(giBufEntry)];
    const uint envBufEntry = entry(ud[1].x, 31u);
    ByteAddressBuffer envBuf = ResourceDescriptorHeap[rawSlot(envBufEntry)];
    const uint expBufEntry = entry(ud[1].x, 23u);
    ByteAddressBuffer expBuf = ResourceDescriptorHeap[rawSlot(expBufEntry)];
    const uint probeBufEntry = entry(ud[1].x, 35u);
    ByteAddressBuffer probeBuf = ResourceDescriptorHeap[rawSlot(probeBufEntry)];
    const uint shBufEntry = entry(ud[1].x, 33u);
    ByteAddressBuffer shBuf = ResourceDescriptorHeap[rawSlot(shBufEntry)];
    const uint sssBufEntry = entry(ud[1].x, 51u);
    ByteAddressBuffer sssBuf = ResourceDescriptorHeap[rawSlot(sssBufEntry)];
    Buffer<float4> tileListBuf = ResourceDescriptorHeap[slot(ud[1].y, 1u)];
    Texture2D<float4> depthTex = ResourceDescriptorHeap[slot(ud[1].x, 86u)];
    Texture2D<uint4> tileMaskTex = ResourceDescriptorHeap[slot(ud[1].x, 56u)];
    Texture2D<float4> altDepthTex = ResourceDescriptorHeap[slot(ud[1].x, 94u)];
    Texture2D<uint4> gbufMatTex = ResourceDescriptorHeap[slot(ud[1].x, 58u)];
    Texture2D<float4> gbufCTex = ResourceDescriptorHeap[slot(ud[1].x, 70u)];
    Texture2D<float4> gbufDTex = ResourceDescriptorHeap[slot(ud[1].x, 78u)];
    Texture2D<float4> gbufExtraTex = ResourceDescriptorHeap[slot(ud[1].x, 113u)];
    Texture2D<float4> gbufETex = ResourceDescriptorHeap[slot(ud[1].x, 95u)];
    Texture2D<float4> gbufNormRoughTex = ResourceDescriptorHeap[slot(ud[1].y, 5u)];
    Texture2D<float4> hfTexA = ResourceDescriptorHeap[slot(ud[1].x, 52u)];
    Texture2D<float4> hfTexB = ResourceDescriptorHeap[slot(ud[1].x, 107u)];
    Buffer<float4> noiseBuf = ResourceDescriptorHeap[slot(ud[1].x, 48u)];
    Texture2D<float4> bentNormTex = ResourceDescriptorHeap[slot(ud[1].x, 100u)];
    Buffer<float4> transProbeBuf = ResourceDescriptorHeap[slot(ud[1].y, 4u)];
    Texture2D<float4> skyMapTex = ResourceDescriptorHeap[slot(ud[1].x, 92u)];
    Buffer<float4> probeAgeBuf = ResourceDescriptorHeap[slot(ud[1].x, 46u)];
    Texture2D<uint4> giFlagsTex = ResourceDescriptorHeap[slot(ud[1].y, 8u)];
    Texture2D<float4> probeAtlasTex = ResourceDescriptorHeap[slot(ud[1].x, 79u)];
    Texture2D<float4> gbufSpecNormTex = ResourceDescriptorHeap[slot(ud[1].y, 10u)];
    Buffer<float4> probeColorBuf = ResourceDescriptorHeap[slot(ud[1].y, 0u)];
    RWTexture2D<float4> uavTab1_352 = ResourceDescriptorHeap[slot(ud[1].y, 11u)];
    RWTexture2D<float4> uavTab1_384 = ResourceDescriptorHeap[slot(ud[1].y, 12u)];
    RWTexture2D<float4> uavTab1_416 = ResourceDescriptorHeap[slot(ud[1].y, 13u)];
    RWTexture2D<float4> uavTab1_448 = ResourceDescriptorHeap[slot(ud[1].y, 14u)];
    RWTexture2D<float4> uavTab1_480 = ResourceDescriptorHeap[slot(ud[1].y, 15u)];
    RWTexture2D<float4> uavTab1_512 = ResourceDescriptorHeap[slot(ud[1].y, 16u)];

    const uint groupId = gid.x + ud[1].z;

    // 1. Load main CBV, full-res viewport dimensions, and resolve tile list 1 pixel coordinate.
    const uint camBias = bias(camBufEntry);
    float4 cam68 = asfloat(camBuf.Load4(raw_off(camBias, 68u)));

    uint4 cbMain496 = constants(cbMain, 31u);
    const int   maxLayers        = asint(cbMain496.y);
    const uint  checkerboardMode = cbMain496.z;
    const float bentPowDefault   = asfloat(cbMain496.w);

    uint tilesW = ((uint)cam68.x + 15u) >> 4u;
    uint tilesH = ((uint)cam68.y + 15u) >> 4u;
    uint shiftAmt = select(checkerboardMode != 0u, 2u, 3u);
    uint maskAmt  = select(checkerboardMode != 0u, 2u, 6u);
    uint tileIdx  = tilesW * tilesH + (groupId >> shiftAmt);

    uint tileWord = WaveReadLaneFirst(asuint(tileListBuf[min(tileIdx, BUF_MAX_INDEX)].x));

    uint localX = ((groupId << 3u) & 8u) + gtid.x;
    uint localY = ((groupId & maskAmt) << 1u) + gtid.y;
    uint pixX   = (tileWord & 65535u) + localX;
    uint pixY   = (tileWord >> 16u) + select(checkerboardMode != 0u, ((tileWord + localX) & 1u) + (localY << 1u), localY);
    const uint2 pix = uint2(pixX, pixY);

    float4 screenParams = asfloat(constants(cbMain, 1u));
    if (((float)pixX > screenParams.x - 1.0f) | ((float)pixY > screenParams.y - 1.0f))
    {
        return;
    }

    uint2 cbMain32zw = constants(cbMain, 2u).zw; // +32 .zw
    const uint frameIndex = cbMain32zw.x;
    const uint packFlag   = cbMain32zw.y;

    // 2. Depth == 0 or optional 16x16 tile skip mask -> unified early clear.
    float depth = depthTex.Load(int3(pix, 0)).x;

    bool doClear = (depth == 0.0f);
    if (!doClear)
    {
        uint2 tileEnable = constants(cbTile, 157u).zw; // +2512 .zw
        if ((tileEnable.x != 0u) & (tileEnable.y != 0u))
        {
            doClear = (asuint(tileMaskTex.Load(int3(pix >> 4u, 0)).x) != 0u);
        }
    }

    if (doClear)
    {
        if (packFlag != 0u)
        {
            RWTexture2D<float4> outDiffP = uavTab1_480;
            outDiffP[pix] = 0.0f;
        }
        else
        {
            RWTexture2D<float4> outDiffU = uavTab1_448;
            outDiffU[pix] = 0.0f;
        }
        return;
    }

    // 3. Reconstruct camera ray, full-res depth, world position, and G-buffer flags.
    const float2 uv = saturate((float2(pix) + 0.5f) * screenParams.zw);

    float4 cam8  = asfloat(camBuf.Load4(raw_off(camBias, 8u)));
    float4 cam24 = asfloat(camBuf.Load4(raw_off(camBias, 24u)));
    float3 cam40 = asfloat(camBuf.Load3(raw_off(camBias, 40u)));

    float2 fullPixF = cam68.xy * uv;
    uint2  fullPix  = uint2(fullPixF);
    float2 fullNdc  = float2(
        mad(cam68.z + cam68.z, (float)fullPix.x + 0.5f, -1.0f),
        mad(-(cam68.w + cam68.w), (float)fullPix.y + 0.5f, 1.0f));
    float3 rayDir  = reconstruct_ray(fullNdc, cam8, cam24, cam40);
    float3 viewDir = normalize(rayDir);

    bool useAltDepth = (constants(cbMain, 20u).y & 1u) != 0u;
#ifdef VINT_SHARE_DEPTH
    // Reuse only the same texture, integer coordinates and mip.
    float fullDepth;
    [branch] if (!useAltDepth && all(fullPix == pix))
        fullDepth = depth;
    else
        fullDepth = useAltDepth
#else
    float fullDepth = useAltDepth
#endif
        ? abs(altDepthTex.Load(int3(fullPix, 0)).x)
        : depthTex.Load(int3(fullPix, 0)).x;

    float linearZ    = cam8.x / ((cam8.y + 1.0f) - fullDepth);
    float invLinearZ = 1.0f / linearZ;
    float3 posRel    = rayDir * linearZ;

    float3 camNegPos = asfloat(constants(cbCam, 12u).xyz);
    float3 worldPos  = posRel - camNegPos;

    // 4. Compact material/SSS translucency decode (verified bit-exact across all 32 matIds).
    const uint giBias  = bias(giBufEntry);
    const uint envBias = bias(envBufEntry);

    uint  gbufMatY    = asuint(gbufMatTex.Load(int3(fullPix, 0)).y);
    bool  isFoliage   = ((gbufMatY >> 3u) & 1u) != 0u;
    float foliageMask = select(isFoliage, 1.0f, 0.0f);

    bool   hasTrans  = false;
    bool   isSub3    = false;
    float  sssThick  = 0.0f;
    float3 transTint = 0.0f;

    if (((gbufMatY & 3u) != 1u) & ((gbufMatY & 7u) != 4u))
    {
        uint  matId  = ((uint)(255.0f * gbufCTex.Load(int3(fullPix, 0)).w)) & 31u;
        float gbufDw = gbufDTex.Load(int3(fullPix, 0)).w;

        [branch]
        if (matId == 19u)
        {
            hasTrans = true;
            sssThick = gbufDw;
            float2 extraZW = gbufExtraTex.Load(int3(fullPix, 0)).zw;
            uint val16 = ((uint)(255.0f * extraZW.y) << 8u) + (uint)(255.0f * extraZW.x);
            uint profIdx = envBuf.Load(raw_off(envBias, select(val16 > 32767u, 1504u, 1508u)));

            uint sssBase = bias(sssBufEntry);
            uint profOff = profIdx * 48u;
            float3 sssRGB = asfloat(sssBuf.Load3(raw_off(sssBase, profOff + 16u))) * 0.00100000005f;
            if (any(sssRGB > 0.0f))
            {
                float3 p36 = asfloat(sssBuf.Load3(raw_off(sssBase, profOff + 36u)));
                float d = lerp(p36.y, p36.z, exp2(p36.x * log2(1.0f - sssThick)));
                float3 e = exp2((-0.48089835f * d) / max(9.99999975e-05f, sssRGB));
                transTint = (0.25f * e * mad(e, e, 3.0f)) * THREE_BY_PI;
            }
        }
        else
        {
            uint matBit = 1u << matId;
            bool alwaysTrans = (matBit & 0x181400A0u) != 0u; // matId in {5, 7, 18, 20, 27, 28}
            bool condTrans   = ((matBit & 0x0000181Cu) != 0u) & (gbufDw > 0.0f); // matId in {2, 3, 4, 11, 12}
            hasTrans = alwaysTrans | condTrans;
            if (hasTrans)
            {
                bool doScalar = (matId == 5u) | (matId == 27u) | (gbufDw > 0.0f);
                if (doScalar)
                {
                    float oneMinusEy = 1.0f - gbufETex.Load(int3(fullPix, 0)).y;
                    float thickIn = select(
                        matId == 27u,
                        (float)(((uint)(255.0f * gbufDw) >> 4u) & 15u) * 0.0666666701f,
                        gbufDw);
                    sssThick = saturate(oneMinusEy * thickIn);
                    float s = 0.200000003f * sssThick;
                    if (s > 0.0f)
                    {
                        float a = saturate(sssThick + sssThick);
                        float e = exp2(mad(a * a, 0.0913706869f, -0.0961796716f) / max(9.99999975e-05f, s));
                        float v = (0.25f * e * mad(e, e, 3.0f)) * THREE_BY_PI;
                        transTint = v.xxx;
                    }
                }
            }
        }
        isSub3 = hasTrans & ((gbufMatY & 7u) == 3u);
    }

    // 5. Decode G-buffer normal/roughness, heightfield tint, blue noise, and jittered probe grid pos.
    float4 normRough = gbufNormRoughTex.Load(int3(pix, 0));
    float3 N = decode_oct24(normRough.xyz);
    float  roughLin = (float)(((uint)(255.0f * normRough.w)) & 127u) * 0.00787401572f;
    float  roughSq  = max(0.00100000005f, roughLin * roughLin);

#ifndef VINT_GATHER_PREFETCH
    float  hfMinZ = asfloat(envBuf.Load(raw_off(envBias, 1744u)));
    float3 hfP0   = asfloat(envBuf.Load3(raw_off(envBias, 1756u))); // maxZ, scaleX, scaleY
    float2 hfBias = asfloat(envBuf.Load2(raw_off(envBias, 1772u)));
#endif

    uint3 gridMeta = giBuf.Load3(raw_off(giBias, 1796u)); // gridW, gridH, cellSize
    const uint  gridW     = gridMeta.x;
    const uint  gridH     = gridMeta.y;
    const float cellSizeF = (float)gridMeta.z;

#ifndef VINT_GATHER_PREFETCH
#include "heightfield.hlsl"
#endif

    uint noiseIdx  = (pixX & 127u) | ((pixY << 7u) & 16256u) | ((frameIndex << 14u) & 114688u);
    uint noiseWord = asuint(noiseBuf[noiseIdx].x);
    float2 bnXY    = ((float2(noiseWord & 255u, (noiseWord >> 8u) & 255u) + 0.5f) * 0.00390625f) * 2.0f - 1.0f;
    uint   bnZBits = asuint(((float)((noiseWord >> 16u) & 255u) + 0.5f) * 0.00390625f);

    float  jitterScale = asfloat(constants(cbMain, 6u).z); // +96 .z
    float2 jitterDir   = bnXY * jitterScale;
    uint2  jitPix      = uint2(mad(cellSizeF, jitterDir, fullPixF));
#ifdef VINT_SHARE_DEPTH
    // Share reconstructed position on a coincident jitter sample.
    float3 jitPos = posRel;
    [branch] if (any(jitPix != fullPix)) {
#endif
    float2 jitNdc      = float2(
        mad(cam68.z + cam68.z, (float)jitPix.x + 0.5f, -1.0f),
        mad(-(cam68.w + cam68.w), (float)jitPix.y + 0.5f, 1.0f));
    float3 jitRay   = reconstruct_ray(jitNdc, cam8, cam24, cam40);
    float  jitDepth = useAltDepth
        ? abs(altDepthTex.Load(int3(jitPix, 0)).x)
        : depthTex.Load(int3(jitPix, 0)).x;
    float  jitZ     = cam8.x / ((cam8.y + 1.0f) - jitDepth);
#ifdef VINT_SHARE_DEPTH
        jitPos = jitRay * jitZ;
    }
#else
    float3 jitPos   = jitRay * jitZ;
#endif

    float negPlaneD = -dot(posRel, N);
    float relPlaneD = abs(dot(jitPos, N) + negPlaneD) * invLinearZ;
    float jitAtten  = mad(exp2(-10000.0f * (relPlaneD * relPlaneD)), 0.75f, 0.25f);
    float2 gridPos  = mad(jitAtten, jitterDir, fullPixF / cellSizeF);

    // 6. Unified 6-pass probe-grid reservoir sampling (2x2 footprint + 2 fallback neighbors).
    const uint probeBase = bias(probeBufEntry);

#include "reservoir.hlsl"

    // 7. 5-tap bent-normal cross filter and cone-clamped L2 SH basis.
    float3 bnR = mad(bentNormTex.Load(int3(pixX + 1u, pixY,      0)).xyz, 2.0f, -1.0f);
    float3 bnL = mad(bentNormTex.Load(int3(pixX - 1u, pixY,      0)).xyz, 2.0f, -1.0f);
    float3 bnD = mad(bentNormTex.Load(int3(pixX,      pixY + 1u, 0)).xyz, 2.0f, -1.0f);
    float3 bnU = mad(bentNormTex.Load(int3(pixX,      pixY - 1u, 0)).xyz, 2.0f, -1.0f);
    float3 bnC = mad(bentNormTex.Load(int3(pixX,      pixY,      0)).xyz, 2.0f, -1.0f);

    float wR = select(dot(bnR, N) > 0.0f, 0.800000012f, 0.0f);
    float wL = select(dot(bnL, N) > 0.0f, 0.800000012f, 0.0f);
    float wD = select(dot(bnD, N) > 0.0f, 0.800000012f, 0.0f);
    float wU = select(dot(bnU, N) > 0.0f, 0.800000012f, 0.0f);

    float invBnW   = 1.0f / (1.0f + wR + wL + wD + wU);
    float3 bnAvg   = (bnC + wR * bnR + wL * bnL + wD * bnD + wU * bnU) * invBnW;
    float bnLenAvg = (length(bnC) + wR * length(bnR) + wL * length(bnL) + wD * length(bnD) + wU * length(bnU)) * invBnW;
    float3 bentVec = normalize(bnAvg) * bnLenAvg;
    float  bentLen = length(bentVec);

    float4 cbMain224 = asfloat(constants(cbMain, 14u));
    float3 shDir   = N;
    float  aoFinal = bentLen;
    float  coneCos = -1.0f;
    if (bentLen < 1.0f)
    {
        float camScale = asfloat(constants(cbCam, 5u).y); // +80 .y
        float distT    = saturate(0.0500000007f * camScale * cam68.y * invLinearZ);
        float pExp     = lerp(cbMain224.x, select(isFoliage, cbMain224.y, bentPowDefault), distT);
        aoFinal        = exp2(pExp * log2(bentLen));

        float aoWeight = asfloat(constants(cbMain, 13u).w); // +208 .w
        if (hasTrans)
        {
            float aoWeightTrans = asfloat(constants(cbMain, 15u).z); // +240 .z
            aoWeight = lerp(aoWeight, aoWeightTrans, saturate(sssThick + sssThick));
        }
        float aoBlend = mad(aoWeight, aoFinal - 1.0f, 1.0f);
        coneCos       = saturate(1.0f - aoBlend);
        if (aoBlend > 0.0f)
        {
            float3 bentUnit = bentVec / aoFinal;
            shDir = normalize(lerp(bentUnit, N, aoBlend));
        }
    }

    float c2 = coneCos * coneCos;
    float oneMinusC2 = 1.0f - c2;
    float z1 = 0.488602519f * mad(-c2, coneCos, 1.0f);
    float z2 = mad(3.0f, mad(-c2, c2, 1.0f), -2.0f * oneMinusC2);

    SHBasis shB;
    shB.b0 = 0.886227012f * oneMinusC2;
    shB.b1 = (2.09439516f * shDir.x) * z1;
    shB.b2 = (2.09439516f * shDir.y) * z1;
    shB.b3 = (2.09439516f * shDir.z) * z1;
    shB.b4 = (0.858085513f * shDir.x * shDir.z) * z2;
    shB.b5 = (0.858085513f * shDir.y * shDir.z) * z2;
    shB.b6 = (0.858085513f * shDir.x * shDir.y) * z2;
    shB.b7 = (0.429042757f * (shDir.x * shDir.x - shDir.y * shDir.y)) * z2;
    shB.b8 = mad(shDir.z * shDir.z, 0.743123889f, -0.247707963f) * z2;

    // 8. Unified L2 SH evaluation across top-4 probes (plus single-probe fallback if sum == 0).
    const uint shBase = bias(shBufEntry);

    float3 shAcc      = 0.0f;
    float  shWSum     = 0.0f;
    float3 fallbackSh = 0.0f;

    [loop]
    for (uint k = 0u; k < 5u; ++k)
    {
        bool isFallback = (k == 4u);
        int pid = select(k == 0u, topIdx.x,
                  select(k == 1u, topIdx.y,
                  select(k == 2u, topIdx.z,
                  select(k == 3u, topIdx.w, selectedProbe))));
        float pw = select(k == 0u, topWeight.x,
                   select(k == 1u, topWeight.y,
                   select(k == 2u, topWeight.z,
                   select(k == 3u, topWeight.w, 0.0f))));
        bool active = select(isFallback, shWSum == 0.0f, (pw > 0.0f) & (pid != -1));
        if (active)
        {
            float3 rgb = eval_probe_sh(shBuf, shBase, pid, shB);
            if (isFallback)
            {
                fallbackSh = rgb;
            }
            else
            {
                float3 comp = select(rgb > 1.0f, sqrt(rgb), rgb);
                shAcc  = mad(comp, pw, shAcc);
                shWSum += pw;
            }
        }
    }

    float2 expCur = asfloat(expBuf.Load2(min(bias(expBufEntry), RAW_MAX_OFFSET)));

    float3 diffIrr;
    if (shWSum > 0.0f)
    {
        float3 avg = shAcc / shWSum;
        float3 expanded = select(avg > 1.0f, avg * avg, avg);
        diffIrr = (expanded * INV_PI) * expCur.x;
    }
    else
    {
        diffIrr = (fallbackSh * INV_PI) * expCur.x;
    }

    // 9. Translucent back-lit RGB9E5 probe radiance (only when hasTrans && non-zero transTint).
    [branch]
    if (hasTrans & any(transTint > 0.0f))
    {
        float3 transAcc  = 0.0f;
        float  transWSum = 0.0f;
        float3 transFb   = 0.0f;

        [loop]
        for (uint k = 0u; k < 5u; ++k)
        {
            bool isFb = (k == 4u);
            int pid = select(k == 0u, topIdx.x,
                      select(k == 1u, topIdx.y,
                      select(k == 2u, topIdx.z,
                      select(k == 3u, topIdx.w, selectedProbe))));
            float pw = select(k == 0u, topWeight.x,
                       select(k == 1u, topWeight.y,
                       select(k == 2u, topWeight.z,
                       select(k == 3u, topWeight.w, 0.0f))));
            bool active = select(isFb, transWSum == 0.0f, pw > 0.0f);
            if (active)
            {
                float3 rgb = unpack_rgb9e5(asuint(transProbeBuf[min(asuint(pid), BUF_MAX_INDEX)].x));
                if (isFb)
                {
                    transFb = rgb;
                }
                else
                {
                    transAcc  = mad(rgb, pw, transAcc);
                    transWSum += pw;
                }
            }
        }

        float3 transIrr = (transWSum > 0.0f) ? (transAcc / transWSum) : transFb;
        diffIrr = mad(transIrr * transTint, expCur.x, diffIrr);
    }

#ifdef VINT_GATHER_PREFETCH
    float  hfMinZ = asfloat(envBuf.Load(raw_off(envBias, 1744u)));
    float3 hfP0   = asfloat(envBuf.Load3(raw_off(envBias, 1756u))); // maxZ, scaleX, scaleY
    float2 hfBias = asfloat(envBuf.Load2(raw_off(envBias, 1772u)));
#include "heightfield.hlsl"
#endif

    // 10. Distant ambient tint and sky fallback.
    float4 cbMain416  = asfloat(constants(cbMain, 26u));
    float  cbMain464z = asfloat(constants(cbMain, 29u).z); // +464 .z
    float  distFade   = lerp(
        saturate(mad(linearZ, cbMain416.x, cbMain416.y)),
        saturate(mad(linearZ, cbMain416.z, cbMain416.w)),
        cbMain464z);

    float3 ambientTint = asfloat(giBuf.Load3(raw_off(giBias, 2016u)));
    diffIrr = mad(ambientTint, distFade * foliageMask, diffIrr);

    float skyWeight = asfloat(giBuf.Load(raw_off(giBias, 1860u)));
    if (skyWeight > 0.0f)
    {
        float2 cbMain432  = asfloat(constants(cbMain, 27u).xy);
        float  skyExp     = asfloat(giBuf.Load(raw_off(giBias, 1868u)));
        float  skyLodMax  = asfloat(constants(cbTile, 138u).w); // +2208 .w
        float4 skyUVXform = asfloat(constants(cbTile, 139u));
        float3 envSkyTint = asfloat(envBuf.Load3(raw_off(envBias, 1276u)));

        float hTerm  = exp2(skyExp * log2(saturate(mad(worldPos.z, cbMain432.x, cbMain432.y))));
        float skyLod = skyLodMax * saturate(1.0f - hTerm);
        float2 skyUV = mad(skyUVXform.zw, worldPos.xy, skyUVXform.xy);

        float3 skySample = skyMapTex.SampleLevel(s1, skyUV, skyLod).xyz;

        float4 skyCircle = asfloat(constants(cbTile, 141u));
        float3 skyAdd    = asfloat(constants(cbTile, 180u).yzw); // +2880 .yzw

        float skyGain  = skyWeight * (distFade * aoFinal);
        float nzBias   = 0.100000001f - N.z;
        float nzWeight = mad(saturate(1.0f - nzBias), hTerm, saturate(nzBias));
        float3 skyContrib = (mad(skySample, skyGain, skyAdd) * envSkyTint) * nzWeight;

        float radialFade = 1.0f;
        if (skyCircle.z != -1.0f)
        {
            float dist2D = length(worldPos.xy - skyCircle.xy);
            float t = saturate(mad(skyCircle.z, dist2D, -skyCircle.w) / (1.0f - skyCircle.w));
            radialFade = mad(t * t, mad(-2.0f, t, 3.0f), 9.99999975e-05f);
        }
        diffIrr = mad(skyContrib, radialFade, diffIrr);
    }

    float3 diffFinal = (diffIrr * hfTint) * expCur.y;
    if (packFlag != 0u)
    {
        RWTexture2D<float4> outDiffP = uavTab1_480;
        outDiffP[pix] = asfloat(pack_rgb9e5(diffFinal)).xxxx;
    }
    else
    {
        RWTexture2D<float4> outDiffU = uavTab1_448;
        outDiffU[pix] = float4(diffFinal, 0.0f);
    }

    // 11. Store GI roughness/probe-age metadata.
    const uint probeMetaIdx = min(asuint(selectedProbe), BUF_MAX_INDEX);
    uint  ageByte = asuint(probeAgeBuf[probeMetaIdx].y);
    float agePow  = asfloat(constants(cbMain, 8u).x);
    float ageVal  = exp2(agePow * log2(mad(-0.00392156886f, (float)ageByte, 1.0f)));

    float bentDotN = saturate(1.17647052f * dot(shDir * bentLen, N));
    uint  metaWord = select(noProbeFound, 128u, 0u) | ((uint)(7.0f * bentDotN) << 4u) | (uint)(15.0f * ageVal);
    RWTexture2D<float4> outMetaTex = uavTab1_352;
    outMetaTex[pix] = float4(asfloat(metaWord), 0.0f, 0.0f, 0.0f);

    // 12. Specular octahedral probe atlas lookups (unified [loop] sharing tangent basis & probe header).
    uint giFlags = asuint(giFlagsTex.Load(int3(pix, 0)).y);
    const bool doSpec1   = (giFlags & 4u) != 0u;
    const bool doSpec2   = ((giFlags >> 3u) & 1u) != 0u;
    const bool isEvenPix = ((pixX | pixY) & 1u) == 0u;

    RWTexture2D<float4> outSpec1Tex = uavTab1_384;
    if (!doSpec1)
    {
        outSpec1Tex[pix] = 0.0f;
    }

    uint3 selProbeRaw = 0u;
    if (doSpec1 | doSpec2 | isEvenPix)
    {
        selProbeRaw = probeBuf.Load3(raw_off(probeBase, asuint(selectedProbe) * 12u));
    }

    if (doSpec1 | doSpec2)
    {
        float2 invAtlasSize = asfloat(giBuf.Load2(raw_off(giBias, 1812u)));
        float  mipScale     = asfloat(constants(cbMain, 16u).y); // +256 .y
        float3 pN           = decode_norm8x3(selProbeRaw.z);

        // Shared Frisvad/Duff tangent basis and atlas tile origin for both specular lobes.
        float s        = select(pN.z >= 0.0f, 1.0f, -1.0f);
        float invDenom = 1.0f / (pN.z + s);
        float a        = pN.y * invDenom;
        float b        = pN.x * invDenom;
        float ab       = a * pN.x;
        float3 basisX  = float3(mad(b, s * pN.x, -1.0f), s * ab, s * pN.x);
        float3 basisY  = float3(ab, mad(a, pN.y, -s), pN.y);
        float2 tileXY  = float2((float)((asuint(selectedProbe) << 3u) & 2040u), (float)((asuint(selectedProbe) >> 5u) & 134217720u));

        [loop]
        for (uint sp = 0u; sp < 2u; ++sp)
        {
            if (select(sp == 0u, !doSpec1, !doSpec2))
            {
                continue;
            }

            float3 surfN = N;
            float  rSq   = roughSq;
            if (sp == 0u)
            {
                float4 specNR = gbufSpecNormTex.Load(int3(pix, 0));
                surfN = decode_oct24(specNR.xyz);
                rSq   = max(0.00100000005f, specNR.w * specNR.w);
            }

            float3 R  = mad(surfN, -2.0f * dot(viewDir, surfN), viewDir);
            float  lx = dot(R, basisX);
            float  ly = dot(R, basisY);
            float  lz = dot(R, pN);

            float ax = abs(lx);
            float ay = abs(ly);
            float t  = min(ax, ay) / (max(ax, ay) + 5.42101086e-20f);
            float poly = mad(t, -0.0251390971f, 0.0419038832f);
            poly = mad(poly, t, 0.08817707f);
            poly = mad(poly, t, -0.247333735f);
            poly = mad(poly, t, 0.00615720171f);
            poly = mad(poly, t, 0.636226535f);
            float phi = select(ax < ay, mad(-poly, t, 0.999995947f), mad(poly, t, 4.06758545e-06f));

            float r  = sqrt(1.0f - abs(lz));
            float v  = r * phi;
            float u  = mad(r, -phi, r);
            float eu = asfloat(asuint(select(lz < 0.0f, 1.0f - v, u)) ^ (asuint(lx) & 0x80000000u));
            float ev = asfloat(asuint(select(lz < 0.0f, 1.0f - u, v)) ^ (asuint(ly) & 0x80000000u));
            float2 octUV = mad(float2(eu + ev, eu - ev), 0.5f, 0.5f);

            float mipF    = min(2.0f, log2(mad(8.0f, max(0.0f, mad(mipScale, rSq, -0.125f)), 1.0f)));
            float mip0    = min(3.0f, floor(mipF));
            float mip1    = min(3.0f, mip0 + 1.0f);
            float mipFrac = frac(mipF);

            float res0 = (float)(8u >> ((uint)mip0 & 31u));
            float2 uv0 = mad(8.0f * clamp(octUV * res0, 0.5f, res0 - 0.5f), 1.0f / res0, tileXY) * invAtlasSize;
            float3 s0rgb = probeAtlasTex.SampleLevel(s0, uv0, mip0).xyz;

            float res1 = (float)(8u >> ((uint)mip1 & 31u));
            float2 uv1 = mad(8.0f * clamp(octUV * res1, 0.5f, res1 - 0.5f), 1.0f / res1, tileXY) * invAtlasSize;
            float3 s1rgb = probeAtlasTex.SampleLevel(s0, uv1, mip1).xyz;

            float3 specRGB = lerp(s0rgb, s1rgb, mipFrac);
            if (sp == 0u)
            {
                float x   = min(10.0f, 0.0199999996f * linearZ);
                float exP = exp2(1.44269502f * x);
                float exN = exp2(-1.44269502f * x);
                float th  = saturate((exP - exN) / (exP + exN));
                float2 specAo = isSub3
                    ? asfloat(constants(cbMain, 15u).xy)
                    : cbMain224.zw;
                float aoExp   = max(specAo.x, specAo.y * (th * th));
                float aoScale = exp2(log2(saturate(bentDotN)) * aoExp);
                outSpec1Tex[pix] = float4(specRGB * aoScale, 0.0f);
            }
            else
            {
                RWTexture2D<float4> outSpec2Tex = uavTab1_416;
                outSpec2Tex[pix] = float4(specRGB, 0.0f);
            }
        }
    }

    // 13. Half-resolution 6-5-5 probe depth-offset output (even pixels only).
    if (isEvenPix)
    {
        float2 pNdc = float2(
            mad(cam68.z + cam68.z, (float)(selProbeRaw.x & 8191u) + 0.5f, -1.0f),
            mad(-(cam68.w + cam68.w), (float)((selProbeRaw.x >> 13u) & 8191u) + 0.5f, 1.0f));
        float pRayZ = mad(cam40.x, pNdc.x, mad(cam40.y, pNdc.y, cam40.z));
        float dz    = mad(-pRayZ, asfloat(selProbeRaw.y), posRel.z);

        float invRange = asfloat(constants(cbTile, 172u).w); // +2752 .w
        uint p16 = asuint(probeColorBuf[probeMetaIdx].x);

        float c0 = saturate((float)(p16 & 63u) * 0.0158730168f);
        float c1 = saturate((float)((p16 >> 6u) & 31u) * 0.0322580636f);
        float c2 = saturate((float)((p16 >> 11u) & 31u) * 0.0322580636f);
        c0 = saturate(mad(invRange, c0, dz) / invRange);

        uint packed16 = (uint)(63.0f * c0) | ((uint)(31.0f * c1) << 6u) | ((uint)(31.0f * c2) << 11u);
        RWTexture2D<float4> outHalfTex = uavTab1_512;
        outHalfTex[pix >> 1u] = asfloat(packed16).xxxx;
    }
}
