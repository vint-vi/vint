// Bakes the scene tone map into the game's 3D LUT, one texel per thread, for the
// post shader and the output pass. LUT_GAMUT_COMPRESSION: 1 runs ACES reference
// gamut compression first.

#include "../quasilog.hlsli"
#include "./tonemap.hlsli"

// LUT description buffer.
static const uint LUT_CODING = 0;             // float4: 1 / (size - 1), unused, scale, offset
static const uint LUT_GAMUT_LIMITS = 16;      // float3: cyan, magenta, yellow
static const uint LUT_GAMUT_THRESHOLDS = 28;  // float3
static const uint LUT_GAMUT_EXPONENT = 40;

[numthreads(16, 16, 1)]
void main(uint3 SV_DispatchThreadID: SV_DispatchThreadID) {
  uint slot = GetPassSlot();
  SlotBuffer params = LoadParamBuffer(slot);
  SlotBuffer lut = LoadSlotBuffer(slot + 64u);
  RWTexture3D<float4> output = ResourceDescriptorHeap[GetSlotDescriptor(slot + 32u)];

  // --- Texel coordinates -> linear BT.709 ---
  float4 coding = asfloat(lut.Uint4(LUT_CODING));
  float3 coord = SV_DispatchThreadID * coding.x;
  float3 scene = max(1e-12f, quasilog::Decode(coord));

  float3 aces = ap0::from::BT709(scene);
#if LUT_GAMUT_COMPRESSION
  // PhotopicDRT and PsychoV handle wide-gamut input themselves.
  if (RENODX_TONE_MAP_TYPE != TONE_MAP_TYPE_PHOTOPIC_DRT && RENODX_TONE_MAP_TYPE != TONE_MAP_TYPE_PSYCHOV) {
    float3 ap1 = ApplyAcesGamutCompression(
        mul(renodx::color::AP0_TO_AP1_MAT, aces),
        lut.Float3(LUT_GAMUT_LIMITS), lut.Float3(LUT_GAMUT_THRESHOLDS), lut.Float(LUT_GAMUT_EXPONENT));
    aces = mul(renodx::color::AP1_TO_AP0_MAT, ap1);
  }
#endif

  output[SV_DispatchThreadID] = float4(ToneMapForOutput(aces, params), 1.f);
}
