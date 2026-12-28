// Each instance refers to one geometry with zero hit-group contribution.
// The synthetic material word lives in its lane's input row at byte 12.
ByteAddressBuffer lanes : register(t0, space1);
RaytracingAccelerationStructure scene : register(t250, space1);
RWByteAddressBuffer result : register(u0, space1);

#define heap_ByteAddressBuffer(slot) lanes
#define _36 scene
#define _37 scene
static RayQuery<RAY_FLAG_CULL_BACK_FACING_TRIANGLES | RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES> _1183;
static RayQuery<RAY_FLAG_CULL_BACK_FACING_TRIANGLES | RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES> _1492;
static RayQuery<RAY_FLAG_CULL_BACK_FACING_TRIANGLES | RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES> _1618;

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

    uint events = 0u, reads = 0u, status = 0u, distance = 0u;
    uint shift_T4_260 = lane + 12u;
    uint _cap = args.y;
    float _460 = direction.x, _471 = direction.y, _476 = direction.z;
    if (args.x == 1u)
    {
        float _1174 = origin.x, _1175 = origin.y, _1172 = origin.z;
        uint _1066 = args.z;
        /* FIRST */
        result.Store4(row + 16u, uint4(_1220, _1222, _1218, uint(_capped1)));
        result.Store4(row + 32u, uint4(uint(_3971), uint(_4433), uint(_1214), 1u));
    }
    else if (args.x == 2u)
    {
        float _1485 = origin.x, _1486 = origin.y, _1487 = origin.z;
        uint _1384 = args.z;
        /* SECOND */
        result.Store4(row + 16u, uint4(_1528, _1530, _1532, _1534));
        result.Store4(row + 32u, uint4(_1536, _1538, _1540, _1526));
        result.Store4(row + 48u, uint4(uint(_3975), uint(_4439), uint(_1523), 2u));
    }
    else
    {
        float _1615 = origin.x, _1616 = origin.y, _1617 = origin.z;
        float _1610 = asfloat(args.z);
        bool _1512 = !isnan(_460), _1517 = !isnan(_471), _1522 = !isnan(_476);
        uint _1530 = extra.x, _1536 = extra.y, _1538 = extra.z, _1613 = extra.w;
        /* THIRD */
        result.Store4(row + 16u, uint4(_1642, _1644, _1645, _1647));
        result.Store4(row + 32u, uint4(_1640, uint(_3979), uint(_4440), uint(_1637)));
    }
    result.Store4(row, uint4(events, reads, status, distance));
}
