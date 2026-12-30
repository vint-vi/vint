// VINT, 2026-12-30. EngineHook bindings for the shared RenoDX sources.
// MIT licenses and attribution in shaders/renodx/LICENSE.txt and SOURCE.txt.
// Replace common.hlsli's VINT descriptor-list ABI with native direct indexing.
#ifndef SRC_GAMES_GTA6_COMMON_HLSLI_
#define SRC_GAMES_GTA6_COMMON_HLSLI_
#include "../../../../shaders/renodx/gta6/shared.hlsli"

#if __SHADER_TARGET_STAGE == __SHADER_STAGE_COMPUTE
// Title user dword 5 in the LUT compute programs is the second view table.
cbuffer PassTable : register(b1, space3) { uint pass_base; };
#else
// User dword 8 in the HDR output and calibration pixel programs is the first.
cbuffer PassTable : register(b0, space3) { uint pass_base; };
#endif
uint GetPassSlot() { return pass_base; }
uint GetSlotDescriptor(uint slot) { return slot >> 5u; }

// Existing native root SRV. The calibration follows the view words, the
// GPU-VA pairs, and the two shared position slots (descriptor/view_word.rs).
ByteAddressBuffer view_words : register(t255, space1);
static const uint NATIVE_TONE = 3u * (1u << 21u) + 2u;
float LoadToneWord(uint index) {
    return asfloat(view_words.Load((NATIVE_TONE + index) * 4u));
}
float3 LoadToneWords3(uint index) {
    return asfloat(view_words.Load3((NATIVE_TONE + index) * 4u));
}

// These passes use parameter buffers and ordinary constants. Only buffers
// have a nonzero view word. Bits 26..29 encode a raw buffer's start remainder.
struct ConstantData { uint4 data[32]; };
struct SlotBuffer {
    uint descriptor;
    uint word;
    uint Uint(uint offset) {
        [branch] if (word == 0) {
            ConstantBuffer<ConstantData> parameters = ResourceDescriptorHeap[descriptor];
            return parameters.data[offset >> 4u][(offset >> 2u) & 3u];
        }
        ByteAddressBuffer raw = ResourceDescriptorHeap[descriptor];
        return raw.Load(offset + ((word >> 26u) & 15u));
    }
    uint4 Uint4(uint offset) {
        return uint4(Uint(offset), Uint(offset + 4u), Uint(offset + 8u), Uint(offset + 12u));
    }
    float Float(uint offset) { return asfloat(Uint(offset)); }
    float2 Float2(uint offset) { return asfloat(uint2(Uint(offset), Uint(offset + 4u))); }
    float3 Float3(uint offset) { return asfloat(uint3(Uint(offset), Uint(offset + 4u), Uint(offset + 8u))); }
    float4 Float4(uint offset) { return asfloat(Uint4(offset)); }
    float3x3 Float3x3(uint offset) {
        return float3x3(Float3(offset), Float3(offset + 12u), Float3(offset + 24u));
    }
};
SlotBuffer LoadSlotBuffer(uint slot) {
    SlotBuffer buffer;
    buffer.descriptor = GetSlotDescriptor(slot);
    buffer.word = view_words.Load(buffer.descriptor * 4u);
    return buffer;
}
SlotBuffer LoadParamBuffer(uint slot) { return LoadSlotBuffer(slot); }

// The engine's blue noise (64x64, 32 slices) at a pixel, mapped to -1..1.
// Triangular reshapes it to a triangular distribution.
float SampleBlueNoise(Texture2DArray<float4> noise_texture, uint2 position, uint slice, bool use_triangular) {
  float noise = noise_texture.Load(int4(position & 63u, slice, 0)).x * 2.f - 1.f;
  return use_triangular ? sign(noise) * (1.f - sqrt(1.f - abs(noise))) : noise;
}

// The two title output shaders use nearest, clamp, LOD zero. Read the
// matching texel without adding any static or heap sampler to the root.
float4 SamplePoint(Texture2D<float4> image, float2 uv) {
    uint width, height;
    image.GetDimensions(width, height);
    uint2 size = uint2(width, height);
    return image.Load(int3(min(uint2(saturate(uv) * size), size - 1u), 0));
}
#endif
