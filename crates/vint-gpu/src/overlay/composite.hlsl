// The source and destination rectangles occupy disjoint halves of scratch.
// The cached panel has a byte coverage plane following its encoded rows.
ByteAddressBuffer panel : register(t0);
ByteAddressBuffer previous : register(t1);
RWByteAddressBuffer scratch : register(u0);
cbuffer Layout : register(b0) {
    uint width, height, pitch, offset;
    uint mode, blur, masked;
    float fade, tilt, tab;
};

uint address(uint2 p) { return p.y * pitch + p.x * (mode == 2 ? 8 : 4); }

float3 decode(uint2 v) {
    if (mode == 2) return f16tof32(uint3(v.x & 65535, v.x >> 16, v.y & 65535));
    if (mode == 1 || mode == 3) {
        float3 code = float3(uint3(v.x, v.x >> 10, v.x >> 20) & 1023);
        return mode == 3 ? pq_to_linear(code / 1023.0) : code;
    }
    // Both inputs have the same channel order, including BGRA.
    return float3(uint3(v.x, v.x >> 8, v.x >> 16) & 255);
}

float3 scene(int2 p) {
    uint a = address(clamp(p, int2(0,0), int2(width,height)-1));
    uint2 v = uint2(scratch.Load(a), 0);
    if (mode == 2) v.y = scratch.Load(a+4);
    return decode(v);
}

[numthreads(8,8,1)]
void main(uint2 p : SV_DispatchThreadID) {
    if (p.x >= width || p.y >= height) return;
    uint a = address(p);
    // Inverse projection about the centre. The sign of the perspective
    // term reverses for the exit, while the upload remains immutable.
    float2 size = float2(width,height);
    float2 uv = (float2(p)+0.5)/size - 0.5;
    uv /= (0.96 + 0.04*fade) + tilt*0.045*uv.y;
    bool inside = all(abs(uv) < 0.5);
    uint2 q = min(uint2(saturate(uv+0.5)*size), uint2(width,height)-1);
    uint src = address(q);
    float opacity = inside ? fade : 0;
    if (masked != 0) {
        uint mask = width*q.y + q.x;
        opacity *= ((panel.Load(height*pitch + (mask & ~3u)) >> ((mask & 3)*8)) & 255) / 255.0;
    }
    // Keep untouched PQ pixels bit exact and avoid transfer functions
    // across the transparent parts of the overlay.
    if (mode == 3 && opacity == 0) {
        scratch.Store(offset+a, scratch.Load(a));
        return;
    }
    uint2 v = uint2(panel.Load(src), 0);
    if (mode == 2) v.y = panel.Load(src+4);
    float3 colour = decode(v);
    if (tab < 1) {
        uint2 old = uint2(previous.Load(src), 0);
        if (mode == 2) old.y = previous.Load(src+4);
        colour = lerp(decode(old), colour, smoothstep(0,1,tab));
    }
    if (opacity < 1.0) {
        float3 bg = scene(p);
        if (blur != 0 && opacity > 0) {
            // Separable 5-tap binomial weights evaluated in a single dispatch.
            float weights[5] = {1,4,6,4,1};
            bg = 0;
            [unroll] for (int y=-2; y<=2; ++y)
                [unroll] for (int x=-2; x<=2; ++x)
                    bg += scene(int2(p)+int2(x,y)) * (weights[x+2]*weights[y+2]/256.0);
        }
        colour = lerp(bg, colour, opacity);
    }
    if (mode == 2) {
        uint3 h = f32tof16(colour);
        scratch.Store2(offset+a, uint2(h.x | (h.y<<16), h.z | 0x3c000000u));
    } else {
        if (mode == 3) colour = linear_to_pq(colour) * 1023.0;
        uint3 c = (uint3)round(colour);
        scratch.Store(offset+a, (mode == 1 || mode == 3) ? c.x | (c.y<<10) | (c.z<<20) | 0xc0000000u
                                          : c.x | (c.y<<8) | (c.z<<16) | 0xff000000u);
    }
}
