#include <metal_stdlib>
using namespace metal;
kernel void k(device const uint4 *in [[buffer(0)]], device uint *out [[buffer(1)]], uint i [[thread_position_in_grid]]) {
  uint4 v = in[i];
  out[i] = uint(as_type<ushort>(bfloat(as_type<ulong>(uint2(v.x, v.y)))));
}
