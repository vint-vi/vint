// VINT, 2026-12-30. EngineHook bindings for VINT HDR. See shaders/renodx/SOURCE.txt (MIT).
#include "hdr_scene.hlsli"
// From RenoDX's GTA VI mod (../renodx/SOURCE.txt).
// The HDR calibration menu's paper-white page: tone maps the menu's linear
// BT.709 image as the TonemapOnly LUT builders do, for the output pass.

#include "../../../../shaders/renodx/gta6/tonemap/tonemap.hlsli"

float4 main(
    precise noperspective float4 SV_Position: SV_Position,
    linear float4 COLOR: COLOR,
    linear float2 TEXCOORD: TEXCOORD) : SV_Target {
  uint slot = GetPassSlot();
  SlotBuffer params = LoadParamBuffer(slot);
  Texture2D<float4> scene_texture = ResourceDescriptorHeap[GetSlotDescriptor(slot + 32u)];

  float3 scene = SamplePoint(scene_texture, TEXCOORD).rgb;

  return float4(ToneMapForOutput(ap0::from::BT709(scene), params), 1.f);
}
