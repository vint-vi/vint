// Ray tracing geometry in the title's own forms, made into the ones PC DXR reads:
// quantized positions into three floats, indices packed by meshlet into 16 bits
// each. Our own programs, written from the layout of the data; the tests hold them
// against the same reading on the processor (src/acceleration/decode_tests.rs).
// Root signature: built into the shader (kept in the container).

#define RS "RootConstants(num32BitConstants=4, b0), SRV(t0), SRV(t1), UAV(u0)"
cbuffer Decode : register(b0) {
    uint count;   // vertices, or triangles
    uint stride;  // bytes from one source vertex to the next
    uint flags;   // bit 0: a triangle's first and third corner change places
    uint unused;
};
ByteAddressBuffer source : register(t0);
ByteAddressBuffer placement : register(t1);
RWByteAddressBuffer output : register(u0);

// A position is 64 bits: 24 for x, 24 for y, 16 for z. x fills the high three
// bytes of the first word; y has its low byte in the first word and the others in
// the low half of the second; z is the second's high half.
float3 steps(uint2 word) {
    uint x = word.x >> 8;
    uint y = (word.x & 0xFF) | ((word.y & 0xFFFF) << 8);
    uint z = word.y >> 16;
    return float3(x, y, z);
}

// Where the steps lie: the origin at byte 96, the order of the axes at 108, the
// size of a step at 112.
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void cs_positions(uint3 thread : SV_DispatchThreadID) {
    uint vertex = thread.x;
    if (vertex >= count) return;
    float3 origin = asfloat(placement.Load3(96));
    uint order = placement.Load(108);
    float3 size = asfloat(placement.Load3(112));
    precise float3 offset = size * steps(source.Load2(vertex * stride));
    precise float3 place = origin + offset;
    if (order == 0) place = place.zyx;
    else if (order == 1) place = place.yzx;
    output.Store3(vertex * 12, asuint(place));
}

// The packed indices: a header of 12 bytes (the number of meshlets in the low 17
// bits of its first word, the number of triangles in its second), 16 bytes for each
// meshlet, one word for each triangle, then the vertex list of 16-bit entries. A
// triangle's word names its meshlet (the high 11 bits) and three places of 7 bits
// in that meshlet's part of the list.
static const uint HEADER = 12;
static const uint MESHLET = 16;

struct Packed { uint triangles; uint list; };

Packed packed_buffer() {
    uint2 header = source.Load2(0);
    Packed p;
    p.triangles = HEADER + MESHLET * (header.x & 0x1FFFF);
    p.list = p.triangles + 4 * header.y;
    return p;
}

// The first entry of a meshlet in the vertex list: 16 bits in its second word, the
// 17th is bit 14 of its first.
uint first_entry(uint meshlet) {
    uint2 record = source.Load2(HEADER + MESHLET * meshlet);
    return (record.y & 0xFFFF) + ((record.x & 0x4000) != 0 ? 0x10000 : 0);
}

uint vertex_of(Packed p, uint entry) {
    uint at = p.list + 2 * entry;
    uint word = source.Load(at & ~3u);
    return (at & 2) != 0 ? word >> 16 : word & 0xFFFF;
}

uint3 corners(Packed p, uint triangle_index) {
    uint word = source.Load(p.triangles + 4 * triangle_index);
    uint first = first_entry(word >> 21);
    uint3 v;
    [unroll] for (uint k = 0; k < 3; k++) v[k] = vertex_of(p, first + ((word >> (7 * k)) & 0x7F));
    return (flags & 1) != 0 ? v.zyx : v;
}

// Two triangles a thread: six indices of 16 bits are three whole words.
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void cs_indices(uint3 thread : SV_DispatchThreadID) {
    uint first = thread.x * 2;
    if (first >= count) return;
    Packed p = packed_buffer();
    uint3 a = corners(p, first);
    uint3 b = first + 1 < count ? corners(p, first + 1) : uint3(0, 0, 0);
    output.Store3(thread.x * 12, uint3(a.x | (a.y << 16), a.z | (b.x << 16), b.y | (b.z << 16)));
}
