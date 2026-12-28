// Offscreen activation stages. The missing visibility and spatial score
// computation is supplied by the replay at b0 word 0. Never bind live.
cbuffer User : register(b0) { uint4 words[2]; }
ByteAddressBuffer views : register(t252, space1);
ByteAddressBuffer biases : register(t253, space1);

uint descriptor(uint table, uint index) {
    return views.Load(4 * ((table >> 5) + index));
}

// Mix the probe coordinates and frame seed with 32-bit wraparound.
// Products in the feedback steps use just the low 24 bits of each input.
uint product24(uint a, uint b) {
    return (a & 0xffffff) * (b & 0xffffff);
}

uint2 jitter(uint2 pixel, uint seed) {
    uint3 state = uint3(pixel, seed & 0xffffffu) * 12616645u + 1013904223u;
    state.x += product24(state.y, state.z);
    state.y += product24(state.x, state.z);
    state.z += product24(state.x, state.y);
    state ^= state >> 12;
    state.x += product24(state.y, state.z);
    state.y += product24(state.x, state.z);
    return state.xy & 0xffffffu;
}

uint binIndex(uint2 pixel, uint seed, uint scale, uint2 bins) {
    // A cell is 16 pixels wide after integer downsampling. Round at
    // the centre using a strict threshold, then clamp to the grid.
    uint2 centred = max(pixel / scale, 8u) - 8u;
    uint2 threshold = (centred & 15u) << 20;
    uint2 cell = (centred >> 4) + uint2(threshold > jitter(pixel, seed));
    cell = min(cell, bins - 1);
    return cell.y * bins.x + cell.x;
}

[numthreads(32, 1, 1)]
void main(uint3 group : SV_GroupID, uint lane : SV_GroupIndex) {
    uint id = group.x + words[1].z;
    uint scene = words[1].x;
    uint table = words[1].y;
    ByteAddressBuffer settings = ResourceDescriptorHeap[descriptor(table, 16)];
    uint layers = min(settings.Load(500), 4096u);
    if (layers != 0) {
        uint slot = descriptor(scene, 28);
        ByteAddressBuffer layout = ResourceDescriptorHeap[slot];
        uint2 size = layout.Load2(1796 + biases.Load(4 * slot));
        RWBuffer<float4> rays = ResourceDescriptorHeap[descriptor(table, 13)];
        for (uint layer = 0; layer < layers; ++layer) {
            uint first = (id + layer * size.x * size.y) * 128;
            [unroll] for (uint i = 0; i < 128; i += 32)
                rays[first + lane + i] = asfloat(0xffffu).xxxx;
        }
    }

    if (lane != 0) return;
    uint src = descriptor(table, 10);
    RWByteAddressBuffer probes = ResourceDescriptorHeap[src];
    uint2 record = probes.Load2(12 * id + biases.Load(4 * src));
    if (!(asfloat(record.y) >= 0)) return;

    uint2 pixel = uint2(record.x, record.x >> 13) & 8191u;
    uint bin = binIndex(pixel, settings.Load(40), settings.Load(72), settings.Load2(144));
    ByteAddressBuffer scores = ResourceDescriptorHeap[words[0].x];
    float3 score = asfloat(scores.Load3(id * 12));
    float floorWeight = float(settings.Load(440)) * (1.0f / 96.0f);
    precise float weight = saturate(asfloat(settings.Load(444)) +
        max(max(score.x, floorWeight), 0.5f * saturate(max(score.y, score.z))));
    uint count = uint(weight * ((record.x & (1u << 26)) ? 88.0f : 96.0f));

    RWBuffer<float4> packed = ResourceDescriptorHeap[descriptor(table, 11)];
    packed[id] = asfloat((bin << 8) | count).xxxx;
    uint slot = descriptor(table, 14);
    RWByteAddressBuffer totals = ResourceDescriptorHeap[slot];
    totals.InterlockedAdd(4 * bin + biases.Load(4 * slot), count);
}
