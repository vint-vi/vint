// Raw buffer views that start 4, 8 or 12 bytes past a multiple of 16
// (`view_starts.rs`): every kind of access the translated programs make, by
// heap index as they do. No loop, one group a dispatch.

#define ROOT "RootFlags(CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED), RootConstants(num32BitConstants=8, b0), UAV(u0)"

cbuffer Case : register(b0) {
    uint srv;       // heap index of the read-only view
    uint uav;       // heap index of the writable view
    uint row;       // first word of the case in `result`
    uint at;        // byte, a multiple of 4
    // `change` only:
    uint at_quad;   // byte of a store whose address is a multiple of 16
    uint at_add;    // bytes of the two atomics
    uint at_swap;
    uint expected;  // what the second one compares with
};
RWByteAddressBuffer result : register(u0);

// 19 words at `at`: loads of 1 to 4 words whose address says nothing, then
// loads of 2, 4 and 3 words whose address is a whole number of them. Compilers
// take different ways for the two.
#define READS(view, at, to) { \
    result.Store((to) * 4, view.Load(at)); \
    result.Store2((to) * 4 + 4, view.Load2(at)); \
    result.Store3((to) * 4 + 12, view.Load3(at)); \
    result.Store4((to) * 4 + 24, view.Load4(at)); \
    result.Store2((to) * 4 + 40, view.Load2(((at) >> 3) * 8)); \
    result.Store4((to) * 4 + 48, view.Load4(((at) >> 4) * 16)); \
    result.Store3((to) * 4 + 64, view.Load3(((at) / 12) * 12)); \
}

// Lane `i` reads at `at + 4 i` (an address of its own: vector loads); lane 0
// also at `at` alone (one address for all: scalar loads). Then the sizes.
[RootSignature(ROOT)]
[numthreads(4, 1, 1)]
void read(uint i : SV_GroupIndex) {
    ByteAddressBuffer a = ResourceDescriptorHeap[srv];
    RWByteAddressBuffer b = ResourceDescriptorHeap[uav];
    READS(a, at + 4 * i, row + 38 * i)
    READS(b, at + 4 * i, row + 38 * i + 19)
    if (i == 0) {
        READS(a, at, row + 152)
        READS(b, at, row + 171)
        uint of_a, of_b;
        a.GetDimensions(of_a);
        b.GetDimensions(of_b);
        result.Store2((row + 190) * 4, uint2(of_a, of_b));
    }
}

// Stores of 1 to 4 words side by side from `at`, one of 4 apart, two atomics.
[RootSignature(ROOT)]
[numthreads(1, 1, 1)]
void change() {
    RWByteAddressBuffer b = ResourceDescriptorHeap[uav];
    b.Store(at, 0xA0);
    b.Store2(at + 4, uint2(0xB0, 0xB1));
    b.Store3(at + 12, uint3(0xC0, 0xC1, 0xC2));
    b.Store4(at + 24, uint4(0xD0, 0xD1, 0xD2, 0xD3));
    b.Store4((at_quad >> 4) * 16, uint4(0xF0, 0xF1, 0xF2, 0xF3));
    uint before;
    b.InterlockedAdd(at_add, 5, before);
    result.Store(row * 4, before);
    b.InterlockedCompareExchange(at_swap, expected, 0xE0, before);
    result.Store(row * 4 + 4, before);
}
