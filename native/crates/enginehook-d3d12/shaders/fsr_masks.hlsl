// VINT, 2026-12-30. Port of crates/vint-gpu/src/fsr/masks.hlsl with an embedded root signature.
/* Estimate unstable shading from the motion-compensated HDR residual.
   This is a confidence hint. There is no opaque-only colour tap here. */
cbuffer Controls : register(b0) {
    uint2 size;
    uint valid;
    float exposureRatio;
    float2 jitterDelta;
    float2 motionScale;
};
Texture2D<float4> colour : register(t0);
Texture2D<float> depth : register(t1);
Texture2D<float2> vectors : register(t2);
Texture2D<float4> previous : register(t3);
RWTexture2D<unorm float> reactive : register(u0);
RWTexture2D<unorm float> composition : register(u1);
RWTexture2D<float4> snapshot : register(u2);

float2 classify(float change, float contrast, float divergence) {
    // A spatial edge moving consistently should accumulate normally.
    float unstable = smoothstep(0.12,0.55,change - 0.42*contrast);
    float mixed = smoothstep(0.35,2.5,divergence);
    return float2(0.65*unstable,0.45*unstable*mixed);
}

[RootSignature("RootConstants(num32BitConstants=8, b0), DescriptorTable(SRV(t0, numDescriptors=4), UAV(u0, numDescriptors=3))")]
[numthreads(8,8,1)]
void main(uint2 p : SV_DispatchThreadID) {
    if (any(p >= size)) return;
    float3 c = colour[p].rgb;
    float z = depth[p];
    float2 mv = vectors[p]*motionScale;
    bool usable = all(isfinite(c)) && isfinite(z) && z > 0 && z <= 1;
    snapshot[p] = usable ? float4(clamp(c,0,65504),z) : 0;
    float2 masks = 0;
    float2 q = float2(p) + mv + jitterDelta;
    [branch] if (valid && usable && all(isfinite(mv)) && all(q>=0) && all(q<size-0.5)) {
        float4 old = previous[int2(q+0.5)];
        [branch] if (old.w>0 && abs(old.w-z)<0.04*z) {
            float3 a = max(c,0);
            float3 b = old.rgb*exposureRatio;
            float denom = max(dot(a+b,float3(1,1,1)),0.003);
            float change = dot(abs(a-b),float3(1,1,1))/denom;
            float contrast = 0, divergence = 0;
            [unroll] for (int j=0; j<4; ++j) {
                int2 dir = j<2 ? int2(1,0) : int2(0,1);
                int2 r = clamp(int2(p) + ((j&1) ? dir : -dir),0,int2(size)-1);
                contrast = max(contrast,dot(abs(a-colour[r].rgb),float3(1,1,1))/denom);
                divergence = max(divergence,length(mv-vectors[r]*motionScale));
            }
            masks = classify(change,saturate(contrast),divergence);
        }
    }
    if (!all(isfinite(masks))) masks = 0;
    reactive[p] = masks.x;
    composition[p] = masks.y;
}
