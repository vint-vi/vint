// GPU detile of one console subresource into its copyable footprint.
// The address is the contract's CPU walk, `DetileParams::address`
// (crates/enginehook-contract/src/texture/walk.rs): linear, or the micro
// pattern tables of a non-XOR swizzle. One thread writes one output dword
// of one row; elements of 1 or 2 bytes are gathered four or two at a time.
// Root signature: built into the shader (kept in the container).

#define DETILE_RS \
    "RootConstants(num32BitConstants=20, b0)," \
    "SRV(t0)," \
    "SRV(t1)," \
    "UAV(u0)"

struct Params {
    uint linear_;      // 1: console rows of `pitch` elements
    uint element_bytes;
    uint width;        // elements
    uint height;
    uint first;        // first z (array slice, or 0 for a volume mip)
    uint slab;         // z per micro block (thick) or 1
    uint slice_size;
    uint mip_offset;
    uint pitch;        // console pitch, elements
    uint block_w;
    uint block_h;
    uint block_log2;
    uint tail_x;
    uint tail_y;
    uint table_y;      // dword index of pattern[1] in `tables` (pattern[0] at 0)
    uint table_z;      // dword index of pattern[2]
    uint dst_offset;   // placed footprint offset in `dst`
    uint row_pitch;    // footprint row pitch (bytes)
    uint depth_pitch;  // footprint depth pitch (bytes)
    uint words;        // output dwords per row: ceil(width * element_bytes / 4)
};

ConstantBuffer<Params> p : register(b0);
ByteAddressBuffer src : register(t0);
ByteAddressBuffer tables : register(t1);
RWByteAddressBuffer dst : register(u0);

uint table(uint at) { return tables.Load(at * 4); }

uint address(uint x, uint y, uint z) {
    z += p.first;
    uint slice = z / p.slab;
    uint inner = z % p.slab;
    uint base = slice * p.slice_size + p.mip_offset;
    if (p.linear_ != 0) {
        return base + (y * p.pitch + x) * p.element_bytes;
    }
    x += p.tail_x;
    y += p.tail_y;
    uint row = ((y / p.block_h) * (p.pitch / p.block_w)) << p.block_log2;
    uint column = (x / p.block_w) << p.block_log2;
    uint micro = table(p.table_y + (y % p.block_h)) | table(p.table_z + inner);
    return base + row + column + micro + table(x % p.block_w);
}

// The `n`-byte element at `at` (n = 1 or 2: never across a dword).
uint narrow(uint at, uint n) {
    uint word = src.Load(at & ~3u);
    uint bits = n * 8;
    return (word >> ((at & 3u) * 8)) & ((1u << bits) - 1u);
}

[RootSignature(DETILE_RS)]
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint word = id.x;
    uint y = id.y;
    uint z = id.z;
    if (word >= p.words) {
        return;
    }
    uint n = p.element_bytes;
    uint byte_ = word * 4;
    uint value = 0;
    if (n >= 4) {
        uint x = byte_ / n;
        uint within = byte_ % n;
        value = src.Load(address(x, y, z) + within);
    } else {
        uint per = 4 / n;
        uint x0 = byte_ / n;
        [unroll] for (uint k = 0; k < 4; k++) {
            uint x = x0 + k;
            if (k < per && x < p.width) {
                value |= narrow(address(x, y, z), n) << (k * n * 8);
            }
        }
    }
    dst.Store(p.dst_offset + z * p.depth_pitch + y * p.row_pitch + byte_, value);
}
