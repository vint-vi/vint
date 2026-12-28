// SPDX-License-Identifier: GPL-3.0-or-later
// Offscreen tiled material replay. The three pixel shaders use only
// SV_Position.xy. A single oversized triangle removes internal edges and
// lets the D24 material-class test control both coverage and helper lanes.
float4 main(uint vertex : SV_VertexID) : SV_Position
{
    float2 uv = float2((vertex << 1u) & 2u, vertex & 2u);
    return float4(uv * float2(2.0f, -2.0f) + float2(-1.0f, 1.0f),
                  21845.0f * (1.0f / 65535.0f), 1.0f);
}
