// SPDX-License-Identifier: GPL-3.0-or-later
// Adapted from Vodka Continued contributors, shaders/replace/ (snapshot
// e8f9edcbbb180439e3b2f807ac14a781e6008c8b7f22565fff928b16fbdb3f19).
// Shared in main by opaque and translucent gather. Prefetch moves the
// tint below the SH loop so it is no longer live across the probe loads.
// All inputs are read-only SRVs.
    float4 gi1944 = asfloat(giBuf.Load4(raw_off(giBias, 1944u))); // fogSlope, fogBias, hfFadeRange, hfStrength
    float4 gi1960 = asfloat(giBuf.Load4(raw_off(giBias, 1960u))); // tintA.rgb, tintB.r
    float4 gi1976 = asfloat(giBuf.Load4(raw_off(giBias, 1976u))); // tintB.g, tintB.b, unused, hfHeightBias

    float2 hfUV = mad(hfP0.yz, worldPos.xy, hfBias);
    float hfTex0 = hfTexA.SampleLevel(s0, hfUV, 0.0f).x;
    float hfTex1 = hfTexB.SampleLevel(s0, hfUV, 0.0f).x;

    float invHfRange = 1.0f / gi1944.z;
    invHfRange = select(isinf(invHfRange), abs(invHfRange), invHfRange);
    float hfDelta = mad(-(hfP0.x - hfMinZ), hfTex0, worldPos.z - hfMinZ) - gi1976.w;
    float tHeight = saturate(mad(-gi1944.z, hfTex1, hfDelta) * invHfRange);
    float tDist   = max(0.0f, (1.0f - foliageMask) - saturate(mad(linearZ, gi1944.x, gi1944.y)));
    float3 tintC  = lerp(gi1960.xyz, float3(gi1960.w, gi1976.xy), tDist);
    float  tMask  = saturate(hfTex1 * gi1944.w);
    float3 hfTint = lerp(1.0f, tintC, tMask * (1.0f - tHeight));
