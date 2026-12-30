// The card probe's three pieces of work (src/card_probe.rs), of the NVIDIA flavour alone.
// The root signature is made by the probe.
ByteAddressBuffer raw : register(t0);
cbuffer Words : register(b0) { uint4 words[256]; };
cbuffer Shape : register(b1) { uint mask; uint steps; };
RWByteAddressBuffer result : register(u0);
void keep(uint v) { if (v == 0x9e3779b9) result.Store(0, v); }

[numthreads(64, 1, 1)]
void alu(uint3 id : SV_DispatchThreadID) {
    float4 x = float4(id.x & 255, id.x & 15, id.x & 7, 1) * 0.001;
    float4 k = asfloat(0x3f7fbe77 + mask) * float4(1, 0.5, 0.25, 0.125);
    for (uint i = 0; i < steps; i++) {
        [unroll] for (uint n = 0; n < 16; n++) x = mad(x, k, x.yzwx);
    }
    keep(asuint(x.x) ^ asuint(x.y) ^ asuint(x.z) ^ asuint(x.w));
}

[numthreads(64, 1, 1)]
void read_raw(uint3 id : SV_DispatchThreadID) {
    uint4 v = 0;
    for (uint i = 0; i < steps; i++) v ^= raw.Load4(((id.x * steps + i) & mask) * 16);
    keep(v.x ^ v.y ^ v.z ^ v.w);
}

[numthreads(64, 1, 1)]
void read_constants(uint3 id : SV_DispatchThreadID) {
    uint4 v = 0;
    for (uint i = 0; i < steps; i++) v ^= words[(id.x * steps + i) & 255];
    keep(v.x ^ v.y ^ v.z ^ v.w);
}
