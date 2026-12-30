// The present's compose (src/present/compose.rs): one full-screen triangle; the pixel
// samples plane 0 (the game plane) and plane 1 (the UI plane) with the bilinear clamp
// sampler at its normalised position, so each plane is scaled to the back buffer (a plane
// of its size lands texel for texel). The root signature is made by the compose.
#include "hdr10.hlsli"

Texture2D<float4> base_plane : register(t0);
Texture2D<float4> ui_plane : register(t1);
SamplerState linear_clamp : register(s0);
// Where the screen shows SDR white, in nits: read by `ps_hdr10` alone.
cbuffer Output : register(b0) { float white_nits; };

struct V { float4 at : SV_Position; float2 uv : TEXCOORD0; };

V vs_main(uint id : SV_VertexID) {
    V v;
    v.uv = float2((id << 1) & 2, id & 2);
    v.at = float4(v.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return v;
}

// The premultiplied-alpha composite.
float4 ps_main(V v) : SV_Target {
    float3 base = base_plane.SampleLevel(linear_clamp, v.uv, 0).rgb;
    float4 ui = ui_plane.SampleLevel(linear_clamp, v.uv, 0);
    return float4(ui.rgb + base * (1 - ui.a), 1);
}

// Plane 0 alone, scaled.
float4 ps_base(V v) : SV_Target {
    return float4(base_plane.SampleLevel(linear_clamp, v.uv, 0).rgb, 1);
}

// HDR10: plane 0 is the title's picture, already PQ-coded BT.2020, and passes as it is;
// plane 1 is its SDR interface, premultiplied sRGB, laid over it on the coded values.
float4 ps_hdr10(V v) : SV_Target {
    float3 base = base_plane.SampleLevel(linear_clamp, v.uv, 0).rgb;
    float4 ui = ui_plane.SampleLevel(linear_clamp, v.uv, 0);
    float a = saturate(ui.a);
    return float4(hdr10(ui.rgb / max(a, 1e-4), white_nits) * a + base * (1 - a), 1);
}
