// The present's compose (src/present/compose.rs): one full-screen triangle; the pixel
// samples plane 0 (the game plane) and plane 1 (the UI plane) with the bilinear clamp
// sampler at its normalised position, so each plane is scaled to the back buffer (a plane
// of its size lands texel for texel). The root signature is made by the compose.
// VINT, 2026-12-30. HDR composition in linear Rec.2020 light, including
// independently calibrated UI and the SDR fallback if PQ was refused.
#include "../../../../crates/vint-gpu/src/hdr/pq.hlsl"

Texture2D<float4> base_plane : register(t0);
Texture2D<float4> ui_plane : register(t1);
SamplerState linear_clamp : register(s0);
// Exact order of hdr::constants.
cbuffer Output : register(b0) {
    float paper_white_nits;
    uint mapper;
    float peak_nits;
    float game_nits;
    uint input_pq;
    uint output_pq;
};
// Only the opt-in two-plane stages bind b1. Neutral uses the original stages.
cbuffer Exposure : register(b1) {
    float scene_gain;
};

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

float4 ps_exposed(V v) : SV_Target {
    float3 base = base_plane.SampleLevel(linear_clamp, v.uv, 0).rgb;
    float3 exposed = pow(max(base, 0.0), 2.2) * scene_gain;
    base = pow(saturate(exposed), 1.0 / 2.2);
    float4 ui = ui_plane.SampleLevel(linear_clamp, v.uv, 0);
    return float4(ui.rgb + base * (1 - ui.a), 1);
}

// Plane 0 alone, scaled.
float4 ps_base(V v) : SV_Target {
    return float4(base_plane.SampleLevel(linear_clamp, v.uv, 0).rgb, 1);
}

static const float3x3 p709_to_p2020 = float3x3(
    0.6274039, 0.3292830, 0.0433131,
    0.0690973, 0.9195404, 0.0113623,
    0.0163914, 0.0880133, 0.8955953);
static const float3x3 p2020_to_p709 = float3x3(
    1.6604910, -0.5876411, -0.0728499,
    -0.1245505, 1.1328999, -0.0083494,
    -0.0181508, -0.1005789, 1.1187297);
static const float sdr_knee = 0.75;
// One colour of a plane as linear light in Rec.2020, in nits.
float3 decode_plane(float3 c, uint space) {
    c = !all(isfinite(c)) ? float3(0.0, 0.0, 0.0) : c;
    float3 nits;
    if (space == 1u) {
        // scRGB keeps wide-gamut colour in negative channels until the
        // matrix has run.
        nits = max(mul(p709_to_p2020, c * 80.0), 0.0);
    } else {
        c = max(c, 0.0);
        if (space == 2u || space == 4u) {
            // Studio-range RGB uses codes 64..940 on a ten-bit plane.
            if (space == 4u) c = (c * 1023.0 - 64.0) / 876.0;
            nits = pq_to_linear(saturate(c));
        } else if (space == 3u) {
            nits = mul(p709_to_p2020, c * paper_white_nits);
        } else {
            if (space == 5u) c = saturate((c * 255.0 - 16.0) / 219.0);
            nits = mul(p709_to_p2020, pow(c, 2.2) * paper_white_nits);
        }
    }
    return nits;
}
// One colour of a plane as the output takes it. For HDR10 that is its light
// in Rec.2020 nits. For SDR the same light goes back to Rec.709 with 1.0 =
// paper white; only a plane decoded from HDR light gets the shoulder, so an
// SDR interface keeps its exact colours.
float3 light(float3 c, uint space, float gain) {
    // Apply EV in absolute light before the SDR fallback shoulder or HDR
    // scene mapper. The UI and neutral stages pass a compile-time 1.
    float3 nits = decode_plane(c, space) * gain;
    float3 x = nits;
    if (output_pq == 0u) {
        bool hdr = space == 1u || space == 2u || space == 4u;
        // UI brightness must not change the scene on SDR fallback.
        x = max(mul(p2020_to_p709, nits) / (hdr ? 203.0 : paper_white_nits), 0.0);
        if (hdr) {
            x = min(x, sdr_knee) + (1.0 - sdr_knee) * (1.0 - exp(-max(x - sdr_knee, 0.0) / (1.0 - sdr_knee)));
        }
    }
    return x;
}
#include "../../../../crates/vint-gpu/src/hdr/mapping.hlsl"

// Scene LUTs have already applied their display mapping before the title's
// output shader. Only Game brightness and Neutral work on the PQ signal.
float4 hdr_colour(V v, bool two_planes, float gain) {
    float4 base = base_plane.SampleLevel(linear_clamp, v.uv, 0);
    if (!two_planes && input_pq != 0 && output_pq != 0 && peak_nits == 0) return base;
    uint space = input_pq != 0 ? 2u : 0u;
    float3 scene = light(base.rgb, space, gain);
    if (output_pq != 0 && input_pq != 0 && peak_nits > 0) scene = map_scene(scene);
    float3 sum = scene;
    if (two_planes) {
        float4 ui = ui_plane.SampleLevel(linear_clamp, v.uv, 0);
        float alpha = saturate(ui.a);
        // Filtered edges are premultiplied in gamma space. Decode straight
        // RGB first, keeping additive light outside the covered area.
        float3 covered = saturate(ui.rgb / max(alpha, 1e-4));
        float3 extra = max(ui.rgb - covered * alpha, 0.0);
        sum = light(covered, 0u, 1.0) * alpha + light(extra, 0u, 1.0) + scene * (1.0 - alpha);
    }
    if (output_pq == 0) return float4(pow(saturate(sum), 1.0 / 2.2), 1);
    return float4(linear_to_pq(peak_nits > 0 ? min(sum, peak_nits) : sum), 1);
}
float4 ps_hdr10(V v) : SV_Target { return hdr_colour(v, true, 1.0); }
float4 ps_hdr10_base(V v) : SV_Target { return hdr_colour(v, false, 1.0); }
float4 ps_hdr10_exposed(V v) : SV_Target { return hdr_colour(v, true, scene_gain); }
