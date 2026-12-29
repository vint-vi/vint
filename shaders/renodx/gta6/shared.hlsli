#ifndef SRC_GAMES_GTA6_SHARED_H_
#define SRC_GAMES_GTA6_SHARED_H_

// Changed for VINT: see ../SOURCE.txt.

#include "../shaders/math.hlsl"
#include "../shaders/color/rgb.hlsl"
#include "../shaders/color/pq.hlsl"
#include "../shaders/tonemap/aces.hlsl"

// The settings, from the unused end of the view shift table. The host writes them
// (crates/vint-gpu/src/hdr/tone.rs, which has this layout) and the table starts as
// zeros, so an unwritten one is the game's own tone map.
static const uint TONE_WORDS = (1u << 21) - 32u;
float LoadToneWord(uint index);  // common.hlsli, after the table's declaration
float3 LoadToneWords3(uint index);

#define RENODX_TONE_MAP_TYPE       LoadToneWord(0u)
#define RENODX_PEAK_WHITE_NITS     LoadToneWord(1u)
#define RENODX_DIFFUSE_WHITE_NITS  LoadToneWord(2u)
#define RENODX_TONE_MAP_GAMUT_TO_XYZ \
  float3x3(LoadToneWords3(3u), LoadToneWords3(6u), LoadToneWords3(9u))

#define RENODX_TONE_MAP_EXPOSURE   1.f
#define RENODX_TONE_MAP_HIGHLIGHTS 1.f
#define RENODX_TONE_MAP_SHADOWS    1.f
#define RENODX_TONE_MAP_CONTRAST   1.f
#define RENODX_TONE_MAP_SATURATION 1.f
#define RENODX_TONE_MAP_BLOWOUT    0.f
#define RENODX_TONE_MAP_FLARE      0.f

#define TONE_MAP_TYPE_VANILLA      0
#define TONE_MAP_TYPE_VANILLA_PLUS 1
#define TONE_MAP_TYPE_PHOTOPIC_DRT 2
#define TONE_MAP_TYPE_PSYCHOV      3
#define TONE_MAP_TYPE_SDR          4  // not offered

#endif  // SRC_GAMES_GTA6_SHARED_H_
