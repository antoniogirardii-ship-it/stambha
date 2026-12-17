exec(open('casi.py').read())
HEAD = "#include <metal_stdlib>\nusing namespace metal;\n"
SIG = "kernel void k(device const uint4 *in [[buffer(0)]], device uint *out [[buffer(1)]], uint i [[thread_position_in_grid]]) {\n  uint4 v = in[i];\n"
BF = "  bfloat A = as_type<bfloat>(ushort(v.x)); bfloat B = as_type<bfloat>(ushort(v.z)); bfloat C = as_type<bfloat>(ushort(v.w));\n"
def bfo(e): return BF + f"  out[i] = uint(as_type<ushort>(bfloat({e})));\n"
K = {
 'bf_add': bfo('A + B'), 'bf_sub': bfo('A - B'), 'bf_mul': bfo('A * B'), 'bf_div': bfo('A / B'),
 'bf_mod': bfo('fmod(A, B)'), 'bf_fma': bfo('fma(A, B, C)'), 'bf_fabs': bfo('fabs(A)'),
 'bf_copysign': bfo('copysign(A, B)'), 'bf_fmax': bfo('fmax(A, B)'), 'bf_fmin': bfo('fmin(A, B)'),
 'bf_exp2': bfo('exp2(A)'), 'bf_next': bfo('nextafter(A, B)'), 'bf_fract': bfo('fract(A)'),
 'bf_rint': bfo('rint(A)'), 'bf_round': bfo('round(A)'), 'bf_trunc': bfo('trunc(A)'),
 'bf_floor': bfo('floor(A)'), 'bf_ceil': bfo('ceil(A)'),
 'bf_from_int': "  out[i] = uint(as_type<ushort>(bfloat(int(v.x))));\n",
 'bf_from_uint': "  out[i] = uint(as_type<ushort>(bfloat(v.x)));\n",
 'bf_from_ulong': "  out[i] = uint(as_type<ushort>(bfloat(as_type<ulong>(uint2(v.x, v.y)))));\n",
 'bf_from_long': "  out[i] = uint(as_type<ushort>(bfloat(as_type<long>(uint2(v.x, v.y)))));\n",
 'bf_from_uchar': "  out[i] = uint(as_type<ushort>(bfloat(uchar(v.x))));\n",
 'bf_from_char': "  out[i] = uint(as_type<ushort>(bfloat(char(int(v.x)))));\n",
 'bf_from_short': "  out[i] = uint(as_type<ushort>(bfloat(short(int(v.x)))));\n",
 'f_round': "  out[i] = as_type<uint>(round(as_type<float>(v.x)));\n",
 'f_fract': "  out[i] = as_type<uint>(fract(as_type<float>(v.x)));\n",
 'f_next': "  out[i] = as_type<uint>(nextafter(as_type<float>(v.x), as_type<float>(v.z)));\n",
 'h_round': "  out[i] = uint(as_type<ushort>(round(as_type<half>(ushort(v.x)))));\n",
 'h_fract': "  out[i] = uint(as_type<ushort>(fract(as_type<half>(ushort(v.x)))));\n",
}
order=[]
for k,*_ in C:
    if k not in order: order.append(k)
assert set(order)==set(K), set(order)^set(K)
def sw(s): return s.replace('\\','\\\\').replace('"','\\"').replace('\n','\\n')
lines=[]
for k in order:
    cs=[c for c in C if c[0]==k]
    def tup(c):
        _,a,b,cc,f,g=c
        return f"Caso(a: 0x{a:X}, b: 0x{b:X}, c: 0x{cc:X}, piatto: {('0x%X'%f) if f is not None else 'nil'}, graduale: {('0x%X'%g) if g is not None else 'nil'})"
    lines.append(f'    ("{k}", "{sw(HEAD+SIG+K[k])}}}\\n", [' + ", ".join(tup(c) for c in cs) + "]),")
# file .metal per il controllo in CI
with open('shaders.metal','w') as m:
    for k in order:
        m.write(HEAD.split('\n')[0]+'\n' if False else '')
    m.write(HEAD)
    for k in order:
        m.write(SIG.replace('kernel void k(', f'kernel void {k}(') + K[k] + "}\n")
src = open('prove102.swift.in').read().replace('//CASI//', "\n".join(lines))
open('prove102.swift','w').write(src)
print(len(order), "kernel,", len(C), "casi")
