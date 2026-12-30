// The overlay's finished picture as one quad, pixel for pixel (src/overlay/panel/show.rs).
// The position is clamped before the load: a root view has no bounds.
#include "hdr10.hlsli"

ByteAddressBuffer picture : register(t1);
// `white_nits`: where the screen shows SDR white, read by `ps_hdr10` alone.
cbuffer E : register(b0) { float2 inv; uint at; uint size; float white_nits; };

struct V { float4 at : SV_Position; nointerpolation uint4 box : BOX; };

V vs_main(uint vertex : SV_VertexID) {
    V v;
    v.box = uint4(at & 0xffff, at >> 16, size & 0xffff, size >> 16);
    float2 p = v.box.xy + float2(vertex & 1, vertex >> 1) * v.box.zw;
    v.at = float4(p.x * inv.x - 1, 1 - p.y * inv.y, 0, 1);
    return v;
}

float4 colour(V v) {
    uint2 p = min((uint2)v.at.xy - v.box.xy, v.box.zw - 1);
    uint c = picture.Load((p.y * v.box.z + p.x) * 4);
    return float4(c & 0xff, (c >> 8) & 0xff, (c >> 16) & 0xff, c >> 24) / 255.0;
}

float4 ps_main(V v) : SV_Target { return colour(v); }

// The same colour (premultiplied sRGB) on an HDR10 back buffer.
float4 ps_hdr10(V v) : SV_Target {
    float4 c = colour(v);
    float a = saturate(c.a);
    return float4(hdr10(c.rgb / max(a, 1e-4), white_nits) * a, a);
}
