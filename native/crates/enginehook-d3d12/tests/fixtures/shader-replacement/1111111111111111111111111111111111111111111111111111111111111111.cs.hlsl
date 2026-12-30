// Test-only replacement: a trivial compute stage under a made-up key. It
// binds one UAV in the translator's root view space and runs 64 threads.
RWByteAddressBuffer output : register(u0, space1);

[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    output.Store(id.x * 4, id.x);
}
