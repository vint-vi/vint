// Keep the translated interface. Word 5 is a byte offset into 32-byte
// descriptors. The lookup buffer holds one heap index per descriptor.
cbuffer UserData : register(b0) { uint4 user[2]; }
ByteAddressBuffer lookup : register(t252, space1);
groupshared float quadrants[4];

uint descriptorIndex(uint offset) {
    uint address = ((user[1].y + offset) >> 5) * 4;
    return min(WaveReadLaneFirst(lookup.Load(address)), 999999u);
}

[WaveSize(64)]
[numthreads(256, 1, 1)]
void main(uint3 group : SV_GroupID, uint threadIndex : SV_GroupIndex) {
    // Four 8x8 Morton-ordered waves. Preserve the lane order for ties.
    uint quadrant = WaveReadLaneFirst(threadIndex) >> 6;
    uint index = (quadrant << 6) | WaveGetLaneIndex();
    uint2 bits = uint2(index, index >> 1) & 0x55u;
    bits = (bits | (bits >> 1)) & 0x33u;
    uint2 local = (bits | (bits >> 2)) & 0x0fu;
    Texture2D<float4> depth = ResourceDescriptorHeap[descriptorIndex(0)];
    float sampleDepth = depth.Load(int3(group.xy * 16 + local, 0)).x;
    float peak = WaveActiveMax(sampleDepth);
    if (WaveIsFirstLane())
        quadrants[quadrant] = peak;
    GroupMemoryBarrierWithGroupSync();

    if (index == 0) {
        float top = max(quadrants[0], quadrants[1]);
        float bottom = max(quadrants[2], quadrants[3]);
        globallycoherent RWTexture2D<float4> tiles = ResourceDescriptorHeap[descriptorIndex(32)];
        tiles[group.xy] = max(top, bottom).xxxx;
    }
}
