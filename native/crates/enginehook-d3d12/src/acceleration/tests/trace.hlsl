// Six rays, 5 apart along x, through a top-level structure: for each the
// index of the instance hit plus one, or 0.
RaytracingAccelerationStructure scene : register(t0);
RWByteAddressBuffer hits : register(u0);

[RootSignature("SRV(t0), UAV(u0)")]
[numthreads(6, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    RayDesc ray;
    ray.Origin = float3(id.x * 5 + 0.25, 0.25, -1);
    ray.Direction = float3(0, 0, 1);
    ray.TMin = 0;
    ray.TMax = 10;
    RayQuery<RAY_FLAG_FORCE_OPAQUE> query;
    query.TraceRayInline(scene, 0, 0xFF, ray);
    query.Proceed();
    hits.Store(id.x * 4, query.CommittedStatus() == COMMITTED_TRIANGLE_HIT ? query.CommittedInstanceIndex() + 1 : 0);
}
