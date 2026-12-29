// Test only (tone/replay.rs): one triangle with the signature the title's blits take.
struct Corner {
    float4 at : SV_Position;
    float4 color : COLOR;
    float2 uv : TEXCOORD;
};

Corner main(uint i : SV_VertexID) {
    Corner c;
    c.uv = float2(i & 1, i >> 1) * 2.0;
    c.at = float4(c.uv.x * 2.0 - 1.0, 1.0 - c.uv.y * 2.0, 0.0, 1.0);
    c.color = 1.0;
    return c;
}
