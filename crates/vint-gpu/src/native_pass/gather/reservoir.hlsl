// SPDX-License-Identifier: GPL-3.0-or-later
// Adapted from Vodka Continued contributors, shaders/replace/ (snapshot
// e8f9edcbbb180439e3b2f807ac14a781e6008c8b7f22565fff928b16fbdb3f19).
// Both gather variants visit the same cells and use the same reservoir.
// Keep the weighting and replacement decisions in one implementation.

// Include this body in main to keep the control's expression placement.
// Extracting an HLSL function also changes unrelated DXIL instructions.
    int4   topIdx    = int4(-1, -1, -1, -1);
    float4 topWeight = 0.0f;
    int    bestFallbackIdx   = -1;
    float  bestFallbackScore = 0.0f;
    int    risIdx            = -1;
    float  risWeightSum      = 0.0f;

    if (maxLayers > 0)
    {
        const int    maxGridX   = (int)gridW - 1;
        const int    maxGridY   = (int)gridH - 1;
        const uint   gridStride = gridW * gridH;
        const float2 gridSizeF  = float2((float)gridW, (float)gridH);
        const float  invSafeZ   = 1.0f / max(9.99999975e-06f, linearZ);
        const int    layerCap   = min(maxLayers, 4096);

        const int2   baseCell = int2(gridPos - 0.5f);
        const int2   curCell  = int2(gridPos);
        const float2 cellDiff = (0.5f - gridPos) + floor(gridPos);
        const int    stepX    = select(cellDiff.x < 0.0f, -1, select(cellDiff.x > 0.0f, 1, 0));
        const int    stepY    = select(cellDiff.y < 0.0f, -1, select(cellDiff.y > 0.0f, 1, 0));

#ifdef VINT_GATHER_PREFETCH
        // Every active lane with at least one layer visits all four cells,
        // even if a depth sentinel ends a cell or an edge repeats one.
        // Fetch only these mandatory records together. The shifts below
        // keep them in registers and retain the original x-major order.
        uint x0 = (uint)clamp(baseCell.x, 0, maxGridX);
        uint x1 = (uint)clamp(baseCell.x + 1, 0, maxGridX);
        uint y0 = (uint)clamp(baseCell.y, 0, maxGridY) * gridW;
        uint y1 = (uint)clamp(baseCell.y + 1, 0, maxGridY) * gridW;
        uint4 cell = uint4(y0 + x0, y1 + x0, y0 + x1, y1 + x1);
        uint3 first  = probeBuf.Load3(raw_off(probeBase, cell.x * 12u));
        uint3 second = probeBuf.Load3(raw_off(probeBase, cell.y * 12u));
        uint3 third  = probeBuf.Load3(raw_off(probeBase, cell.z * 12u));
        uint3 fourth = probeBuf.Load3(raw_off(probeBase, cell.w * 12u));

        [loop]
        for (uint pass = 0u; pass < 6u; ++pass)
        {
            uint probeIdx = cell.x;
            uint3 pRaw = first;
            if (pass >= 4u)
            {
                // The first fallback can suppress the second one.
                if (risWeightSum != 0.0f) break;
                int cx = select(pass == 4u, curCell.x + stepX, curCell.x);
                int cy = select(pass == 4u, curCell.y, curCell.y + stepY);
                probeIdx = (uint)clamp(cy, 0, maxGridY) * gridW + (uint)clamp(cx, 0, maxGridX);
                pRaw = probeBuf.Load3(raw_off(probeBase, probeIdx * 12u));
            }

            [loop]
            for (int layer = 0; layer < layerCap; ++layer)
            {
                if (layer != 0)
                {
                    probeIdx += gridStride;
                    pRaw = probeBuf.Load3(raw_off(probeBase, probeIdx * 12u));
                }
#else
        [loop]
        for (uint pass = 0u; pass < 6u; ++pass)
        {
            if ((pass >= 4u) & (risWeightSum != 0.0f))
            {
                break;
            }

            int cx = select(pass < 4u, baseCell.x + (int)(pass >> 1u), select(pass == 4u, curCell.x + stepX, curCell.x));
            int cy = select(pass < 4u, baseCell.y + (int)(pass & 1u),  select(pass == 4u, curCell.y,         curCell.y + stepY));
            uint cellIdx = (uint)clamp(cy, 0, maxGridY) * gridW + (uint)clamp(cx, 0, maxGridX);

            [loop]
            for (int layer = 0; layer < layerCap; ++layer)
            {
                uint probeIdx = (uint)layer * gridStride + cellIdx;
                uint3 pRaw = probeBuf.Load3(raw_off(probeBase, probeIdx * 12u));
#endif
                float pZ = asfloat(pRaw.y);
                if (pZ < 0.0f)
                {
                    break;
                }

                uint pWord0 = pRaw.x;
                float2 pUV  = (float2(pWord0 & 8191u, (pWord0 >> 13u) & 8191u) + 0.5f) * cam68.zw;
                float2 pNdc = float2(mad(pUV.x, 2.0f, -1.0f), mad(pUV.y, -2.0f, 1.0f));
                float3 pPos = reconstruct_ray(pNdc, cam8, cam24, cam40) * pZ;
                float3 pN   = decode_norm8x3(pRaw.z);

                float2 dGrid = mad(gridSizeF, pUV, -gridPos);
                // The guest rounds Y squared first, then adds it to X squared
                // in one MAD. A dot can contract the opposite pair.
                float gridDist2 = mad(dGrid.x, dGrid.x, dGrid.y * dGrid.y);
                float wSpatial = exp2(-2.88539004f * gridDist2);
                float ndot     = max(0.0f, dot(pN, N));
                float pPlaneD  = abs(dot(pPos, N) + negPlaneD) * invLinearZ;
                float wPlane   = exp2(-500000.0f * (pPlaneD * pPlaneD));
                float absDz    = abs(pZ - linearZ);
                float wDepth   = saturate(mad(-1.33333337f, absDz * invSafeZ, 1.0f));
                float w        = ((ndot * ndot) * wSpatial) * wPlane * wDepth;

                float fbScore = max(0.5f, ndot) / (absDz + 1.0f);
                if (fbScore > bestFallbackScore)
                {
                    bestFallbackScore = fbScore;
                    bestFallbackIdx   = (int)probeIdx;
                }

                if (w > 0.0f)
                {
                    risWeightSum += w;
                    float u = hash24_to_unit(probeIdx + bnZBits);
                    if (u < (w / risWeightSum))
                    {
                        risIdx = (int)probeIdx;
                    }

                    uint  minSlot = 0u;
                    float minW    = topWeight.x;
                    if (topWeight.y < minW) { minSlot = 1u; minW = topWeight.y; }
                    if (topWeight.z < minW) { minSlot = 2u; minW = topWeight.z; }
                    if (topWeight.w < minW) { minSlot = 3u; minW = topWeight.w; }

                    float key = exp2(log2(u) / w);
                    if (key > minW)
                    {
                        topIdx    = select(uint4(0u, 1u, 2u, 3u) == minSlot, (int)probeIdx, topIdx);
                        topWeight = select(uint4(0u, 1u, 2u, 3u) == minSlot, w,             topWeight);
                    }
                }

                if ((pWord0 & 0x80000000u) == 0u)
                {
                    break;
                }
            }
#ifdef VINT_GATHER_PREFETCH
            cell = cell.yzww;
            first = second;
            second = third;
            third = fourth;
#endif
        }
    }

    const bool noProbeFound = (risWeightSum == 0.0f);
    const int selectedProbe = select(risIdx != -1, risIdx, bestFallbackIdx);
