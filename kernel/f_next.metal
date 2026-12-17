#include <metal_stdlib>
using namespace metal;
kernel void k(device const uint4 *in [[buffer(0)]], device uint *out [[buffer(1)]], uint i [[thread_position_in_grid]]) {
  uint4 v = in[i];
  out[i] = as_type<uint>(nextafter(as_type<float>(v.x), as_type<float>(v.z)));
}
