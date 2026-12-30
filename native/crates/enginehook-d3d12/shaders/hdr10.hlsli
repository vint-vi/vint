// An SDR colour (gamma 2.2, BT.709) as the PQ-coded BT.2020 colour that shows its
// white at `white` nits. The numbers are those of
// `enginehook_contract::hdr` (ST 2084, ITU-R BT.2087); a test draws with it and compares
// with `hdr10_codes`.
float3 hdr10(float3 srgb, float white) {
    float3 l = pow(saturate(srgb), 2.2);
    float3 w = float3(dot(l, float3(0.6274039, 0.3292830, 0.0433131)), dot(l, float3(0.0690973, 0.9195404, 0.0113623)),
                      dot(l, float3(0.0163914, 0.0880133, 0.8955953)));
    float3 p = pow(saturate(w * (white / 10000.0)), 0.1593017578125);
    return pow((0.8359375 + 18.8515625 * p) / (1.0 + 18.6875 * p), 78.84375);
}
