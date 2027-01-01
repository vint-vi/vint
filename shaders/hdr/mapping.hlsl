// Input is the graded display plane in absolute, linear Rec.2020, before HUD.
// The scene tone mappers run in the title's own LUT instead (shaders/renodx).
float3 map_scene(float3 nits) {
    float3 rgb = nits / 203.0;
    float headroom = peak_nits / game_nits;
    float brightest = max(rgb.r, max(rgb.g, rgb.b));
    if (brightest <= 0.0) return 0.0;

    [branch] if (mapper == 0u) return min(rgb * game_nits, peak_nits);
    // Neutral. Preserve RGB ratios and the lower 75% of the display.
    float knee = headroom * 0.75;
    float range = headroom - knee;
    float excess = max(brightest - knee, 0.0);
    float mapped = min(brightest, knee) + range * excess / (excess + range);
    return rgb * (game_nits * mapped / brightest);
}
