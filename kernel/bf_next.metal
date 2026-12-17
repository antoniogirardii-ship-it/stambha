#include <metal_stdlib>
using namespace metal;
kernel void k(device const uint4 *in [[buffer(0)]], device uint *out [[buffer(1)]], uint i [[thread_position_in_grid]]) {
  uint4 v = in[i];
  bfloat A = as_type<bfloat>(ushort(v.x)); bfloat B = as_type<bfloat>(ushort(v.z)); bfloat C = as_type<bfloat>(ushort(v.w));
  out[i] = uint(as_type<ushort>(bfloat(nextafter(A, B))));
}
