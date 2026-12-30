// VINT, 2026-12-30. Preserve the title's temporal inputs until presentation.
// Copy unscaled vectors. FSR consumes the matching dispatch's scale separately.
cbuffer Controls : register(b0) {
    uint2 size;
};
Texture2D<float> depth : register(t0);
Texture2D<float2> vectors : register(t1);
RWTexture2D<float> privateDepth : register(u0);
RWTexture2D<float2> privateVectors : register(u1);

[RootSignature("RootConstants(num32BitConstants=2, b0), DescriptorTable(SRV(t0, numDescriptors=2), UAV(u0, numDescriptors=2))")]
[numthreads(8,8,1)]
void main(uint2 p : SV_DispatchThreadID) {
    if (any(p >= size)) return;
    privateDepth[p] = depth[p];
    privateVectors[p] = vectors[p];
}
