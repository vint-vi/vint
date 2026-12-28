Texture2D<float4> plane : register(t0);
Texture2D<float4> overlay_plane : register(t1);
SamplerState stretch : register(s0);
cbuffer Params : register(b0) {
    float exposure_mul;
    float paper_white_nits;
    uint flags;          // bit 0: compose two planes in linear light
    uint base_space;     // hdr::Space codes
    uint over_space;
    uint over_on;
    uint out_kind;       // hdr::Out codes
    uint mapper;
    float peak_nits;      // zero for native PQ or a previously mapped scene
    float game_nits;
};
struct Corner {
    float4 at : SV_Position;
    float2 uv : TEXCOORD0;
};
Corner corner(uint i : SV_VertexID) {
    Corner c;
    c.uv = float2(float(i & 1), float(i >> 1)) * 2.0;
    c.at = float4(c.uv.x * 2.0 - 1.0, 1.0 - c.uv.y * 2.0, 0.0, 1.0);
    return c;
}
// ST 2084 (PQ) and the Rec.709 <-> Rec.2020 matrices, as the standard and
// the primaries define them.
#include "pq.hlsl"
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
float3 light(float3 c, uint space) {
    float3 nits = decode_plane(c, space);
    float3 x = nits;
    if (out_kind == 2u) {
        bool hdr = space == 1u || space == 2u || space == 4u;
        // UI brightness must not change the scene on SDR fallback.
        x = max(mul(p2020_to_p709, nits) / (hdr ? 203.0 : paper_white_nits), 0.0);
        if (hdr) {
            x = min(x, sdr_knee) + (1.0 - sdr_knee) * (1.0 - exp(-max(x - sdr_knee, 0.0) / (1.0 - sdr_knee)));
        }
    }
    return x;
}
#include "mapping.hlsl"
float4 compose(Corner c, bool use_mapper) {
    if ((flags & 2u) != 0u) {
        float4 base = plane.Load(int3(int2(c.at.xy), 0));
        float4 hud = overlay_plane.Sample(stretch, c.uv);
        return hud + base * (1.0 - saturate(hud.a));
    }
    float4 col = plane.Sample(stretch, c.uv);
    // flags & 1: the HDR composer, both planes blended in linear light and
    // written as PQ (HDR10) or gamma 2.2 (the way down to SDR).
    if ((flags & 1u) != 0u) {
        // Already PQ in and out, no overlay: the values stand as they are.
        if (over_on == 0u && base_space == 2u && out_kind == 1u && peak_nits == 0.0 && exposure_mul == 1.0) {
            return col;
        }
        float4 over = over_on != 0u ? overlay_plane.Sample(stretch, c.uv) : float4(0.0, 0.0, 0.0, 0.0);
        float a = saturate(over.a);
        // An opaque interface hides the scene: only its own light is needed.
        if (over_on != 0u && a >= 1.0 && out_kind == 1u) {
            return float4(linear_to_pq(light(over.rgb, over_space)), 1.0);
        }
        float3 over_light = float3(0.0, 0.0, 0.0);
        if (over_on != 0u) {
            if (over_space == 1u || over_space == 3u) {
                // Linear light is homogeneous: the premultiplied value
                // decodes as it is, additive pixels included.
                over_light = light(over.rgb, over_space);
            } else {
                // A gamma curve over a premultiplied value darkens edges:
                // decode the straight colour and scale, then add whatever
                // colour is beyond what the alpha covers.
                float3 covered = saturate(over.rgb / max(a, 1e-4));
                float3 extra = max(over.rgb - covered * a, 0.0);
                over_light = light(covered, over_space) * a + light(extra, over_space);
            }
        }
        float3 scene_light;
        if (out_kind == 1u) {
            scene_light = decode_plane(col.rgb, base_space) * exposure_mul;
            // A menu or SDR video on a PQ chain stays at interface white.
            if (use_mapper && peak_nits > 0 && (base_space == 1u || base_space == 2u || base_space == 4u))
                scene_light = map_scene(scene_light);
        } else {
            scene_light = light(col.rgb, base_space) * exposure_mul;
        }
        float3 sum = over_light + scene_light * (1.0 - a);
        if (out_kind == 2u) {
            return float4(pow(saturate(sum), 1.0 / 2.2), 1.0);
        }
        return float4(linear_to_pq(peak_nits > 0 ? min(sum, peak_nits) : sum), 1.0);
    }
    // The plain SDR path: one plane over the back buffer, as before.
    if (exposure_mul != 1.0) {
        float3 lin = pow(max(col.rgb, 0.0), 2.2) * exposure_mul;
        col.rgb = pow(saturate(lin), 1.0 / 2.2);
    }
    return col;
}

// Keep the larger display transforms out of the SDR and native pipelines.
float4 texel(Corner c) : SV_Target { return compose(c, false); }
float4 mapped(Corner c) : SV_Target { return compose(c, true); }
