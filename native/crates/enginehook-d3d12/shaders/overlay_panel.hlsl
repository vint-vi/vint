// The overlay's finished picture as one quad, pixel for pixel (src/overlay/panel/show.rs).
// The position is clamped before the load: a root view has no bounds.
// VINT, 2026-12-30. Filter copied background only through translucent pixels.
#include "hdr10.hlsli"
#include "../../../../crates/vint-gpu/src/hdr/pq.hlsl"

ByteAddressBuffer backdrop : register(t0);

ByteAddressBuffer picture : register(t1);
// `white_nits`: where the screen shows SDR white, read by `ps_hdr10` alone.
cbuffer E : register(b0) { float2 inv; uint at; uint size; float white_nits; uint bg_pitch, bg_format, bg_size; float fade, tilt; };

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
    // Same inverse projection as regular VINT. Keep settled panels pixel exact.
    [branch] if (fade < 1.0) {
        float2 uv = (v.at.xy - float2(v.box.xy)) / float2(v.box.zw) - 0.5;
        uv /= (0.96 + 0.04 * fade) + tilt * 0.045 * uv.y;
        if (any(abs(uv) >= 0.5)) return 0;
        p = min(uint2((uv + 0.5) * float2(v.box.zw)), v.box.zw - 1);
    }
    uint c = picture.Load((p.y * v.box.z + p.x) * 4);
    return float4(c & 0xff, (c >> 8) & 0xff, (c >> 16) & 0xff, c >> 24) / 255.0;
}

float3 read_scene(int2 p, bool pq) {
    int2 limit = int2(bg_size & 65535, bg_size >> 16) - 1;
    uint2 q = (uint2)clamp(p, int2(0, 0), limit);
    uint addr = q.y * bg_pitch + q.x * (bg_format == 2 ? 8 : 4);
    uint c = backdrop.Load(addr);
    if (bg_format == 2)
        return f16tof32(uint3(c & 65535, c >> 16, backdrop.Load(addr + 4) & 65535));
    if (bg_format == 1) {
        float3 codes = float3(uint3(c, c >> 10, c >> 20) & 1023) / 1023.0;
        return pq ? pq_to_linear(codes) : codes;
    }
    float3 rgb = float3(uint3(c, c >> 8, c >> 16) & 255) / 255.0;
    return bg_format == 3 ? rgb.bgr : rgb;
}

// Same 5x5 binomial kernel as the regular VINT overlay. Samples never
// leave the visible part of this panel, including during resize.
float3 blurred(V v, bool pq) {
    int2 p = int2(v.at.xy) - int2(v.box.xy);
    float weights[5] = {1, 4, 6, 4, 1};
    float3 bg = 0;
    [unroll] for (int y = -2; y <= 2; ++y)
        [unroll] for (int x = -2; x <= 2; ++x)
            bg += read_scene(p + int2(x, y), pq) * (weights[x+2] * weights[y+2] / 256.0);
    return bg;
}

float4 ps_main(V v) : SV_Target {
    float4 c = colour(v);
    [branch] if (bg_pitch != 0 && c.a > 0 && c.a < 1)
        return float4(c.rgb + blurred(v, false) * (1 - c.a), 1) * fade;
    return c * fade;
}

// The same colour (premultiplied sRGB) on an HDR10 back buffer.
float4 ps_hdr10(V v) : SV_Target {
    float4 c = colour(v);
    float a = saturate(c.a);
    float3 text = hdr10(c.rgb / max(a, 1e-4), white_nits);
    [branch] if (bg_pitch != 0 && a > 0 && a < 1)
        return float4(linear_to_pq(lerp(blurred(v, true), pq_to_linear(text), a)), 1) * fade;
    return float4(text * a, a) * fade;
}
