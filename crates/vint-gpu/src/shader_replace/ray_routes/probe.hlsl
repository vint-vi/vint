// Route harness. The inserted blocks include the original guard, counter,
// Proceed loop, hit classification and both post-traversal branches.
ByteAddressBuffer lanes : register(t0, space1);
ByteAddressBuffer params : register(t1, space1);
RaytracingAccelerationStructure _38 : register(t250, space1);
RWByteAddressBuffer result : register(u0, space1);

#define heap_ByteAddressBuffer(slot) params
groupshared uint _48[512];
static RayQuery<RAY_FLAG_FORCE_NON_OPAQUE | RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES> _1984;
static RayQuery<RAY_FLAG_FORCE_NON_OPAQUE | RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES> _2174;

[WaveSize(32)]
[numthreads(32,1,1)]
void main(uint3 id : SV_DispatchThreadID)
{
    uint lane = id.x * 64u;
    uint4 args = lanes.Load4(lane);
    float3 origin = asfloat(lanes.Load3(lane + 16u));
    float3 direction = asfloat(lanes.Load3(lane + 32u));
    uint4 extra = lanes.Load4(lane + 48u);
    uint row = id.x * 192u;
    [unroll]
    for (uint word = 1u; word < 12u; word++)
        result.Store4(row + 16u * word, 0xffffffffu.xxxx);

    uint admitted = 0u, issued = 0u, events = 0u;
    bool active = (args.x & 16u) == 0u;
    if (active)
    {
        uint _1941 = (args.x & 1u) != 0u ? 0u : 1u;
        uint _1933 = (args.x & 2u) != 0u ? 1023u : 37u;
        uint _442 = args.x & 4u;
        bool _448 = 0u == _442;
        uint _1936 = (args.x & 8u) != 0u ? 0x80000000u : 0u;
        uint _cap = args.y, _1938 = args.z, _1945 = args.w;
        uint _1943 = extra.x, _1944 = extra.y, _587 = extra.z;
        bool _4448 = extra.w != 0u;
        uint base_T5_1c0 = 0u, shift_T4_260 = 512u;
        float _658 = origin.x, _661 = origin.y, _664 = origin.z;
        float _460 = direction.x, _471 = direction.y, _476 = direction.z;

        /* SITES */
            // The extracted block opens the _3981 branch.
            result.Store4(row + 32u, uint4(_2301, _2302, _2130, uint(_4454)));
            result.Store4(row + 48u, uint4(_2128, _2129, uint(_3981), uint(_3985)));
        }
    }
    result.Store4(row, uint4(admitted, issued, events, uint(active)));
}
