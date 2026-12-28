// Input is the graded display plane in absolute, linear Rec.2020, before HUD.
// RenoDX works in relative linear BT.709. Keep negative channels across the
// matrix so saturated Rec.2020 colours survive the round trip.
#include "renodx/tonemap/reno_drt.hlsl"
#include "renodx/tonemap/aces.hlsl"
#include "renodx/tonemap/psychov/test22.hlsl"

float3 map_scene(float3 nits) {
    // The native plane already contains the game's look. Use 203 nits as
    // the reference white for the optional display rendering transforms.
    float3 rgb = nits / 203.0;
    float headroom = peak_nits / game_nits;
    float brightest = max(rgb.r, max(rgb.g, rgb.b));
    if (brightest <= 0.0) return 0.0;

    [branch] if (mapper == 0u) return min(rgb * game_nits, peak_nits);
    [branch] if (mapper == 5u) {
        // Neutral. Preserve RGB ratios and the lower 75% of the display.
        float knee = headroom * 0.75;
        float range = headroom - knee;
        float excess = max(brightest - knee, 0.0);
        float mapped = min(brightest, knee) + range * excess / (excess + range);
        return rgb * (game_nits * mapped / brightest);
    }

    float3 input709 = mul(p2020_to_p709, rgb);
    float3 result;
    [branch] if (mapper == 4u) {
        // RenoDX ACES 1 RGC + RRT + ODT. Its reference output is 48 nits,
        // with 10% grey. Normalize grey to 18% as in ApplyACES.
        const float scale = 48.0 / 1.8;
        result = renodx::tonemap::aces::RGCAndRRTAndODT(
            input709, 0.0001 * scale / game_nits, headroom * scale) / scale;
    } else if (mapper == 3u) {
        // PsychoV-22 perceptual preset, BT.2020 limit, auto compression.
        result = renodx::tonemap::psychov::psychotm_test22(
            input709, headroom, 1, 1, 1, 1, 1, 1, 100, 1, 1, 0, 1, 0.18, 0.18, 1, 1, 1, 0);
    } else {
        renodx::tonemap::renodrt::Config cfg =
            renodx::tonemap::renodrt::config::Create(headroom * 100.0, 0.18, 18.0);
        cfg.working_color_space = renodx::color::convert::COLOR_SPACE_BT2020;
        cfg.clamp_color_space = cfg.working_color_space;
        cfg.clamp_peak = cfg.working_color_space;
        cfg.scaling_method = mapper == 1u
            ? renodx::tonemap::renodrt::config::scaling_method::PER_CHANNEL
            : renodx::tonemap::renodrt::config::scaling_method::LUMINANCE;
        result = renodx::tonemap::renodrt::BT709(input709, cfg);
    }
    float3 output2020 = mul(p709_to_p2020, result) * game_nits;
    return all(isfinite(output2020)) ? clamp(output2020, 0.0, peak_nits) : 0.0;
}
