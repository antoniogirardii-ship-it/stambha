// Prove estese della GPU per Stambha: lo stesso programma gira sul Mac vero
// e su macOS in Stambha; ogni riga diversa tra i due è un comportamento da
// correggere. Uso: prove2 <sezione>  (una sezione per processo).
// Sezioni: info formati esteso matematica intera mezza profondita stencil
// forbice conservazione msaa gruppo simd filtro
import Foundation
import Metal

enum Errore: Error, CustomStringConvertible {
    case m(String)
    var description: String {
        switch self { case .m(let s): return s }
    }
}

let sezione = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "info"
guard let d = MTLCreateSystemDefaultDevice(), let q = d.makeCommandQueue() else {
    print("nessuna GPU")
    exit(0)
}

func riga(_ chiave: String, _ valore: String) { print("\(sezione) \(chiave) = \(valore)") }

func esegui(_ nome: String, _ f: () throws -> Void) {
    do { try f() } catch { riga(nome, "(non riuscita: \(error))") }
}

let src = """
#include <metal_stdlib>
using namespace metal;
struct V { float4 p [[position]]; };
vertex V vs(uint i [[vertex_id]]) {
  float2 t = float2((i << 1) & 2, i & 2);
  V v; v.p = float4(t * 2.0 - 1.0, 0.0, 1.0); return v; }
vertex V vsz(uint i [[vertex_id]], constant float &z [[buffer(0)]]) {
  float2 t = float2((i << 1) & 2, i & 2);
  V v; v.p = float4(t * 2.0 - 1.0, z, 1.0); return v; }
// Mezzo quadrato: il triangolo in basso a sinistra, diagonale esclusa a metà.
vertex V vsmezzo(uint i [[vertex_id]]) {
  float2 c[3] = { float2(-1, -1), float2(1, -1), float2(-1, 1) };
  V v; v.p = float4(c[i], 0.0, 1.0); return v; }
fragment float4 colore(V v [[stage_in]], constant float4 &c [[buffer(0)]]) { return c; }
fragment float4 bianco(V v [[stage_in]]) { return float4(1.0); }
kernel void leggi_texture(texture2d<float, access::read> t [[texture(0)]],
                          device float4 *out [[buffer(0)]], uint2 p [[thread_position_in_grid]]) {
  out[p.y * 4 + p.x] = t.read(p); }

kernel void matematica(device const float *x [[buffer(0)]], device uint *o [[buffer(1)]],
                       constant uint &n [[buffer(2)]], uint i [[thread_position_in_grid]]) {
  float v = x[i]; float zero = x[0]; float nanv = x[10];
  uint k = 0;
#define F(e) o[(k++) * n + i] = as_type<uint>(float(e));
  F(v) F(fract(v)) F(floor(v)) F(ceil(v)) F(round(v)) F(rint(v)) F(trunc(v)) F(sign(v))
  F(saturate(v)) F(abs(v)) F(sqrt(v)) F(rsqrt(v)) F(1.0f / v) F(v / zero) F(exp2(v)) F(log2(v))
  F(exp(v)) F(log(v)) F(sin(v)) F(cos(v)) F(tan(v)) F(precise::sin(v)) F(precise::cos(v))
  F(tanh(v)) F(atan(v)) F(atan2(v, 1.0f)) F(atan2(1.0f, v)) F(asin(v)) F(acos(v))
  F(min(v, nanv)) F(max(v, nanv)) F(min(nanv, v)) F(max(nanv, v)) F(fmin(v, nanv)) F(fmax(v, nanv))
  F(clamp(v, 0.0f, 1.0f)) F(float(int(v))) F(float(uint(v))) F(float(short(v))) F(float(uchar(v)))
  F(float(half(v))) F(v * 0.0f) F(v * v) F(pow(v, 2.0f)) F(pow(v, 0.5f)) F(powr(abs(v), 0.5f))
  F(fmod(v, 0.75f)) F(fma(v, 3.0f, 1.0f)) F(mix(0.0f, 10.0f, v)) F(step(0.5f, v))
  F(smoothstep(0.0f, 1.0f, v)) F(copysign(1.0f, v)) F(v - v) F(float(isnan(v))) F(float(isinf(v)))
  F(float(v == v)) F(float(v < 1.0f)) F(float(signbit(v))) F(length(float2(v, 1.0f)))
  F(normalize(float2(v, 1.0f)).x) F(dot(float2(v, v), float2(1.0f, 2.0f))) F(as_type<float>(as_type<uint>(v) & 0x7fffffffu))
}
kernel void intera(device const int *a [[buffer(0)]], device const int *b [[buffer(1)]],
                   device uint *o [[buffer(2)]], constant uint &n [[buffer(3)]],
                   uint i [[thread_position_in_grid]]) {
  int x = a[i]; int y = b[i]; uint ux = uint(x); uint uy = uint(y);
  uint k = 0;
#define I(e) o[(k++) * n + i] = uint(e);
  I(x / y) I(x % y) I(ux / uy) I(ux % uy) I(x << (y & 31)) I(x >> (y & 31)) I(ux >> (y & 31))
  I(x << y) I(x >> y) I(ux >> uy) I(clz(x)) I(ctz(x)) I(popcount(x)) I(mulhi(x, y)) I(mulhi(ux, uy))
  I(abs(x)) I(absdiff(x, y)) I(addsat(x, y)) I(subsat(x, y)) I(hadd(x, y)) I(rhadd(x, y))
  I(min(x, y)) I(max(x, y)) I(clamp(x, -5, 5)) I(reverse_bits(x)) I(rotate(ux, uy))
  I(extract_bits(ux, 4, 8)) I(insert_bits(ux, uy, 4, 8)) I(as_type<uint>(float(x))) I(as_type<uint>(float(ux)))
  I(x * y) I(ux * uy) I(int(short(x))) I(uint(ushort(x))) I(int(char(x))) I(uint(uchar(x)))
}
kernel void mezza(device const float *x [[buffer(0)]], device uint *o [[buffer(1)]],
                  constant uint &n [[buffer(2)]], uint i [[thread_position_in_grid]]) {
  half h = half(x[i]); half z = half(x[0]);
  uint k = 0;
#define H(e) o[(k++) * n + i] = uint(as_type<ushort>(half(e)));
  H(h) H(h * h) H(h + half(1.0)) H(half(1.0) / h) H(h / z) H(sqrt(h)) H(rsqrt(h)) H(exp2(h))
  H(log2(h)) H(sin(h)) H(cos(h)) H(fract(h)) H(floor(h)) H(round(h)) H(rint(h)) H(saturate(h))
  H(min(h, half(0.5))) H(max(h, half(0.5))) H(fma(h, half(3.0), half(1.0))) H(half(float(h) * 1.0001f))
}
kernel void gruppo_leggi(device float *out [[buffer(0)]], uint l [[thread_index_in_threadgroup]]) {
  threadgroup float tg[256];
  out[l] = tg[l];
}
kernel void gruppo_riempi(device float *out [[buffer(0)]], uint l [[thread_index_in_threadgroup]]) {
  threadgroup float tg[256];
  tg[l] = 12345.0 + float(l);
  threadgroup_barrier(mem_flags::mem_threadgroup);
  out[l] = tg[255 - l];
}
kernel void prova_simd(device float *out [[buffer(0)]], uint l [[thread_index_in_threadgroup]],
                 uint s [[thread_index_in_simdgroup]], uint w [[threads_per_simdgroup]]) {
  float v = float(l) + 1.0;
  out[l * 8 + 0] = float(w);
  out[l * 8 + 1] = simd_sum(v);
  out[l * 8 + 2] = simd_shuffle(v, ushort(33));
  out[l * 8 + 3] = simd_shuffle_down(v, ushort(1));
  out[l * 8 + 4] = simd_shuffle_xor(v, ushort(1));
  out[l * 8 + 5] = quad_shuffle(v, ushort(3));
  out[l * 8 + 6] = simd_prefix_exclusive_sum(v);
  out[l * 8 + 7] = float(simd_is_first());
}
kernel void filtro(texture2d<float> t [[texture(0)]], sampler sm [[sampler(0)]],
                   device float4 *out [[buffer(0)]], uint i [[thread_position_in_grid]]) {
  float u = 0.25 + float(i) / 128.0;
  out[i] = t.sample(sm, float2(u, 0.5));
}
"""

let opzioni = MTLCompileOptions()
let lib: MTLLibrary
do {
    lib = try d.makeLibrary(source: src, options: opzioni)
} catch {
    riga("compilazione", "fallita: \(error)")
    exit(0)
}

func funzione(_ nome: String) throws -> MTLFunction {
    guard let f = lib.makeFunction(name: nome) else { throw Errore.m("funzione \(nome) assente") }
    return f
}

func calcolo(_ nome: String) throws -> MTLComputePipelineState {
    try d.makeComputePipelineState(function: try funzione(nome))
}

func buffer(_ lunghezza: Int) throws -> MTLBuffer {
    guard let b = d.makeBuffer(length: lunghezza, options: .storageModeShared) else {
        throw Errore.m("buffer non creato")
    }
    memset(b.contents(), 0, lunghezza)
    return b
}

func buffer<T>(_ valori: [T]) throws -> MTLBuffer {
    let n = MemoryLayout<T>.stride * valori.count
    guard let b = valori.withUnsafeBytes({ d.makeBuffer(bytes: $0.baseAddress!, length: n, options: .storageModeShared) })
    else { throw Errore.m("buffer non creato") }
    return b
}

func comandi(_ corpo: (MTLCommandBuffer) throws -> Void) throws {
    guard let cb = q.makeCommandBuffer() else { throw Errore.m("comandi non creati") }
    try corpo(cb)
    cb.commit()
    cb.waitUntilCompleted()
    if let e = cb.error { throw Errore.m("esecuzione: \(e.localizedDescription)") }
}

func lancia(_ ps: MTLComputePipelineState, griglia: Int, gruppo: Int, buffers: [MTLBuffer],
            texture: MTLTexture? = nil, campionatore: MTLSamplerState? = nil) throws {
    try comandi { cb in
        guard let enc = cb.makeComputeCommandEncoder() else { throw Errore.m("encoder") }
        enc.setComputePipelineState(ps)
        for (i, b) in buffers.enumerated() { enc.setBuffer(b, offset: 0, index: i) }
        if let t = texture { enc.setTexture(t, index: 0) }
        if let s = campionatore { enc.setSamplerState(s, index: 0) }
        enc.dispatchThreads(MTLSize(width: griglia, height: 1, depth: 1),
                            threadsPerThreadgroup: MTLSize(width: gruppo, height: 1, depth: 1))
        enc.endEncoding()
    }
}

func immagine(_ formato: MTLPixelFormat, _ archivio: MTLStorageMode, campioni: Int = 1,
              uso: MTLTextureUsage = [.renderTarget, .shaderRead]) throws -> MTLTexture {
    let td = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: formato, width: 4, height: 4, mipmapped: false)
    if campioni > 1 { td.textureType = .type2DMultisample; td.sampleCount = campioni }
    td.storageMode = archivio
    td.usage = archivio == .memoryless ? [.renderTarget] : uso
    guard let t = d.makeTexture(descriptor: td) else { throw Errore.m("immagine \(formato.rawValue) non creata") }
    return t
}

func pipeline(_ vertice: String, _ frammento: String, colore: MTLPixelFormat?, profondita: MTLPixelFormat = .invalid,
              stencil: MTLPixelFormat = .invalid, campioni: Int = 1) throws -> MTLRenderPipelineState {
    let pd = MTLRenderPipelineDescriptor()
    pd.vertexFunction = try funzione(vertice)
    pd.fragmentFunction = try funzione(frammento)
    if let c = colore { pd.colorAttachments[0].pixelFormat = c }
    pd.depthAttachmentPixelFormat = profondita
    pd.stencilAttachmentPixelFormat = stencil
    pd.rasterSampleCount = campioni
    return try d.makeRenderPipelineState(descriptor: pd)
}

/// Copia i texel di un'immagine 4x4 in un buffer e li rende in esadecimale.
func byte(_ t: MTLTexture, _ perPixel: Int) throws -> [String] {
    let b = try buffer(perPixel * 16)
    try comandi { cb in
        guard let bl = cb.makeBlitCommandEncoder() else { throw Errore.m("blit") }
        bl.copy(from: t, sourceSlice: 0, sourceLevel: 0, sourceOrigin: MTLOrigin(x: 0, y: 0, z: 0),
                sourceSize: MTLSize(width: 4, height: 4, depth: 1), to: b, destinationOffset: 0,
                destinationBytesPerRow: perPixel * 4, destinationBytesPerImage: perPixel * 16)
        bl.endEncoding()
    }
    let p = b.contents().bindMemory(to: UInt8.self, capacity: perPixel * 16)
    return (0..<16).map { i in (0..<perPixel).map { String(format: "%02x", p[i * perPixel + $0]) }.joined() }
}

func compatti(_ valori: [String]) -> String {
    var out: [String] = []
    var i = 0
    while i < valori.count {
        var j = i
        while j + 1 < valori.count && valori[j + 1] == valori[i] { j += 1 }
        out.append(j > i ? "\(valori[i])x\(j - i + 1)" : valori[i])
        i = j + 1
    }
    return out.joined(separator: " ")
}

func f4(_ b: MTLBuffer, _ n: Int) -> [String] {
    let p = b.contents().bindMemory(to: Float.self, capacity: n * 4)
    return (0..<n).map { i in (0..<4).map { String(format: "%.6g", p[i * 4 + $0]) }.joined(separator: ",") }
}

func disegno(colore t: MTLTexture?, carica: MTLLoadAction = .dontCare, pulisci: MTLClearColor = MTLClearColor(),
             salva: MTLStoreAction = .store, profondita: MTLTexture? = nil, caricaP: MTLLoadAction = .dontCare,
             pulisciP: Double = 1.0, stencil: MTLTexture? = nil, caricaS: MTLLoadAction = .dontCare,
             pulisciS: UInt32 = 0, risolvi: MTLTexture? = nil, forbice: MTLScissorRect? = nil,
             _ corpo: ((MTLRenderCommandEncoder) throws -> Void)?) throws {
    let rp = MTLRenderPassDescriptor()
    if let t = t {
        rp.colorAttachments[0].texture = t
        rp.colorAttachments[0].loadAction = carica
        rp.colorAttachments[0].clearColor = pulisci
        rp.colorAttachments[0].storeAction = salva
        if let r = risolvi { rp.colorAttachments[0].resolveTexture = r }
    }
    if let p = profondita {
        rp.depthAttachment.texture = p
        rp.depthAttachment.loadAction = caricaP
        rp.depthAttachment.clearDepth = pulisciP
        rp.depthAttachment.storeAction = p.storageMode == .memoryless ? .dontCare : .store
    }
    if let s = stencil {
        rp.stencilAttachment.texture = s
        rp.stencilAttachment.loadAction = caricaS
        rp.stencilAttachment.clearStencil = pulisciS
        rp.stencilAttachment.storeAction = s.storageMode == .memoryless ? .dontCare : .store
    }
    try comandi { cb in
        guard let enc = cb.makeRenderCommandEncoder(descriptor: rp) else { throw Errore.m("encoder disegno") }
        if let f = forbice { enc.setScissorRect(f) }
        try corpo?(enc)
        enc.endEncoding()
    }
}

/// Quanti dei 16 pixel di un'immagine BGRA8 sono stati disegnati (non zero).
func disegnati(_ t: MTLTexture) throws -> Int {
    try byte(t, 4).filter { $0 != "00000000" }.count
}

let ingressiF: [Float] = [0, -0.0, 1, -1, 0.5, 1.5, 2.5, -2.5, .infinity, -.infinity, .nan,
                          1e-40, 3e38, 16777217, -0.5, 1e10, 0.49999997, 65504, 70000, 6e-8,
                          3.14159265, -7.25, 1e-3, 255.5]
let ingressiA: [Int32] = [7, -7, 7, -7, Int32.min, Int32.max, 0, 1, -1, 1 << 20, 123456789, -2]
let ingressiB: [Int32] = [2, 2, -2, -2, -1, 1, 0, 33, 32, -1, 0, 31]

switch sezione {
case "info":
    riga("gpu", d.name)
    riga("sistema", ProcessInfo.processInfo.operatingSystemVersionString)
    esegui("larghezza") {
        let ps = try calcolo("matematica")
        riga("threadExecutionWidth", "\(ps.threadExecutionWidth)")
        riga("maxTotalThreadsPerThreadgroup", "\(ps.maxTotalThreadsPerThreadgroup)")
    }
    let m = d.maxThreadsPerThreadgroup
    riga("maxThreadsPerThreadgroup", "\(m.width)x\(m.height)x\(m.depth)")
    riga("argumentBuffersSupport", "\(d.argumentBuffersSupport.rawValue)")
    riga("readWriteTextureSupport", "\(d.readWriteTextureSupport.rawValue)")
    riga("currentAllocatedSize", "\(d.currentAllocatedSize > 0)")

case "formati", "esteso":
    // Ogni formato: pulito a un colore, disegnato con un colore, e riletto
    // dallo shader. I byte grezzi mostrano come la GPU li codifica.
    let normale = MTLClearColor(red: 0.3, green: 0.6, blue: 0.9, alpha: 0.5)
    let fuori = MTLClearColor(red: 1.5, green: -0.25, blue: 0.75, alpha: 1.0)
    let c = sezione == "formati" ? normale : fuori
    let lista: [(MTLPixelFormat, Int)] = sezione == "formati"
        ? [(.a8Unorm, 1), (.r8Unorm, 1), (.r8Unorm_srgb, 1), (.r8Snorm, 1), (.r16Unorm, 2), (.r16Snorm, 2),
           (.r16Float, 2), (.rg8Unorm, 2), (.rg8Snorm, 2), (.b5g6r5Unorm, 2), (.a1bgr5Unorm, 2),
           (.abgr4Unorm, 2), (.bgr5A1Unorm, 2), (.r32Float, 4), (.rg16Unorm, 4), (.rg16Snorm, 4),
           (.rg16Float, 4), (.rgba8Unorm, 4), (.rgba8Unorm_srgb, 4), (.rgba8Snorm, 4), (.bgra8Unorm, 4),
           (.bgra8Unorm_srgb, 4), (.rgb10a2Unorm, 4), (.rg11b10Float, 4), (.rgb9e5Float, 4),
           (.bgr10a2Unorm, 4), (.rg32Float, 8), (.rgba16Unorm, 8), (.rgba16Snorm, 8), (.rgba16Float, 8),
           (.rgba32Float, 16), (.bgra10_xr, 8), (.bgra10_xr_srgb, 8), (.bgr10_xr, 4), (.bgr10_xr_srgb, 4)]
        : [(.rgba16Float, 8), (.rg11b10Float, 4), (.rgb9e5Float, 4), (.bgra10_xr, 8),
           (.bgra10_xr_srgb, 8), (.bgr10_xr, 4), (.bgr10_xr_srgb, 4), (.rgba8Unorm, 4), (.rgba8Snorm, 4)]
    let leggi = try? calcolo("leggi_texture")
    for (pf, bpp) in lista {
        let nome = "\(pf.rawValue)"
        esegui("\(nome) pulito") {
            let t = try immagine(pf, .private)
            try disegno(colore: t, carica: .clear, pulisci: c, nil)
            riga("\(nome) pulito", try byte(t, bpp)[0])
        }
        esegui("\(nome) disegnato") {
            let t = try immagine(pf, .private)
            var col = SIMD4<Float>(Float(c.red), Float(c.green), Float(c.blue), Float(c.alpha))
            let ps = try pipeline("vs", "colore", colore: pf)
            try disegno(colore: t, carica: .clear, pulisci: MTLClearColor(red: 0, green: 0, blue: 0, alpha: 0)) { enc in
                enc.setRenderPipelineState(ps)
                enc.setFragmentBytes(&col, length: 16, index: 0)
                enc.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: 3)
            }
            riga("\(nome) disegnato", try byte(t, bpp)[0])
            if let l = leggi {
                let b = try buffer(16 * 16)
                try lancia(l, griglia: 4, gruppo: 4, buffers: [b], texture: t)
                riga("\(nome) riletto", f4(b, 1)[0])
            }
        }
    }

case "matematica", "intera", "mezza":
    let n: Int
    let ps: MTLComputePipelineState
    let ingressi: [MTLBuffer]
    let operazioni: Int
    switch sezione {
    case "matematica":
        n = ingressiF.count; ps = try calcolo("matematica"); ingressi = [try buffer(ingressiF)]; operazioni = 70
        riga("ingressi", ingressiF.map { String(format: "%08x", $0.bitPattern) }.joined(separator: ","))
    case "intera":
        n = ingressiA.count; ps = try calcolo("intera"); ingressi = [try buffer(ingressiA), try buffer(ingressiB)]
        operazioni = 40
        riga("ingressi", zip(ingressiA, ingressiB).map { "\($0)/\($1)" }.joined(separator: ","))
    default:
        n = ingressiF.count; ps = try calcolo("mezza"); ingressi = [try buffer(ingressiF)]; operazioni = 24
    }
    let out = try buffer(operazioni * n * 4)
    let nb = try buffer([UInt32(n)])
    // Il buffer d'uscita parte da un valore riconoscibile: le righe che
    // restano così non sono scritte.
    memset(out.contents(), 0xab, operazioni * n * 4)
    try lancia(ps, griglia: n, gruppo: n, buffers: ingressi + [out, nb])
    let p = out.contents().bindMemory(to: UInt32.self, capacity: operazioni * n)
    for k in 0..<operazioni {
        let valori = (0..<n).map { String(format: "%x", p[k * n + $0]) }
        if valori.allSatisfy({ $0 == "abababab" }) { continue }
        riga(String(format: "op%02d", k), valori.joined(separator: ","))
    }

case "profondita":
    // Profondità senza memoria e privata, con "non mi interessa": da quale
    // valore parte? Disegni a varie z con confronti diversi, contati.
    let ps = try pipeline("vsz", "bianco", colore: .bgra8Unorm, profondita: .depth32Float)
    for archivio in [MTLStorageMode.memoryless, .private] {
        for (confronto, nomeC) in [(MTLCompareFunction.less, "less"), (.greater, "greater"), (.equal, "equal")] {
            for z: Float in [0.0, 0.0001, 0.25, 0.5, 0.9999, 1.0] {
                let nome = "\(archivio == .memoryless ? "memoryless" : "privata") \(nomeC) z=\(z)"
                esegui(nome) {
                    let dd = MTLDepthStencilDescriptor()
                    dd.depthCompareFunction = confronto
                    dd.isDepthWriteEnabled = true
                    guard let ds = d.makeDepthStencilState(descriptor: dd) else { throw Errore.m("stato profondità") }
                    let c = try immagine(.bgra8Unorm, .private)
                    let p = try immagine(.depth32Float, archivio)
                    if archivio == .private {
                        // Prima un disegno che pulisce la profondità a 0.25.
                        try disegno(colore: nil, profondita: p, caricaP: .clear, pulisciP: 0.25, nil)
                    }
                    var zz = z
                    try disegno(colore: c, carica: .clear, profondita: p, caricaP: .dontCare) { enc in
                        enc.setRenderPipelineState(ps)
                        enc.setDepthStencilState(ds)
                        enc.setVertexBytes(&zz, length: 4, index: 0)
                        enc.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: 3)
                    }
                    let quanti = try disegnati(c); riga(nome, "\(quanti)")
                }
            }
        }
    }

case "stencil":
    let ps = try pipeline("vs", "bianco", colore: .bgra8Unorm, stencil: .stencil8)
    for archivio in [MTLStorageMode.memoryless, .private] {
        for rif: UInt32 in [0, 1, 7, 255] {
            let nome = "\(archivio == .memoryless ? "memoryless" : "privata") equal ref=\(rif)"
            esegui(nome) {
                let sd = MTLStencilDescriptor()
                sd.stencilCompareFunction = .equal
                let dd = MTLDepthStencilDescriptor()
                dd.frontFaceStencil = sd
                dd.backFaceStencil = sd
                guard let ds = d.makeDepthStencilState(descriptor: dd) else { throw Errore.m("stato stencil") }
                let c = try immagine(.bgra8Unorm, .private)
                let s = try immagine(.stencil8, archivio)
                if archivio == .private {
                    try disegno(colore: nil, stencil: s, caricaS: .clear, pulisciS: 7, nil)
                }
                try disegno(colore: c, carica: .clear, stencil: s, caricaS: .dontCare) { enc in
                    enc.setRenderPipelineState(ps)
                    enc.setDepthStencilState(ds)
                    enc.setStencilReferenceValue(rif)
                    enc.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: 3)
                }
                let quanti = try disegnati(c); riga(nome, "\(quanti)")
            }
        }
    }

case "forbice":
    // Un'immagine magenta; poi un disegno "non mi interessa" che colora solo
    // l'angolo 2x2 in alto a sinistra e salva: cosa resta fuori?
    let ps = try pipeline("vs", "bianco", colore: .bgra8Unorm)
    let magenta = MTLClearColor(red: 1, green: 0, blue: 1, alpha: 1)
    for (carica, nomeL) in [(MTLLoadAction.dontCare, "dontcare"), (.load, "load")] {
        esegui(nomeL) {
            let t = try immagine(.bgra8Unorm, .private)
            try disegno(colore: t, carica: .clear, pulisci: magenta, nil)
            try disegno(colore: t, carica: carica, forbice: MTLScissorRect(x: 0, y: 0, width: 2, height: 2)) { enc in
                enc.setRenderPipelineState(ps)
                enc.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: 3)
            }
            riga(nomeL, compatti(try byte(t, 4)))
        }
    }
    esegui("dontcare senza disegni") {
        let t = try immagine(.bgra8Unorm, .private)
        try disegno(colore: t, carica: .clear, pulisci: magenta, nil)
        try disegno(colore: t, carica: .dontCare, nil)
        riga("dontcare senza disegni", compatti(try byte(t, 4)))
    }
    esegui("mezzo triangolo dontcare") {
        let pm = try pipeline("vsmezzo", "bianco", colore: .bgra8Unorm)
        let t = try immagine(.bgra8Unorm, .private)
        try disegno(colore: t, carica: .clear, pulisci: magenta, nil)
        try disegno(colore: t, carica: .dontCare) { enc in
            enc.setRenderPipelineState(pm)
            enc.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: 3)
        }
        riga("mezzo triangolo dontcare", compatti(try byte(t, 4)))
    }

case "conservazione":
    // "Non salvare" (store DontCare): cosa ritrova il disegno dopo?
    let ps = try pipeline("vs", "bianco", colore: .bgra8Unorm)
    esegui("store dontcare poi load") {
        let t = try immagine(.bgra8Unorm, .private)
        try disegno(colore: t, carica: .clear, pulisci: MTLClearColor(red: 1, green: 0, blue: 1, alpha: 1), nil)
        try disegno(colore: t, carica: .load, salva: .dontCare) { enc in
            enc.setRenderPipelineState(ps)
            enc.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: 3)
        }
        riga("store dontcare poi load", compatti(try byte(t, 4)))
    }

case "msaa":
    // 4 campioni senza memoria, "non mi interessa", mezzo triangolo bianco,
    // risolto in un'immagine prima magenta.
    esegui("risolto") {
        let pm = try pipeline("vsmezzo", "bianco", colore: .bgra8Unorm, campioni: 4)
        let ms = try immagine(.bgra8Unorm, .memoryless, campioni: 4)
        let r = try immagine(.bgra8Unorm, .private)
        try disegno(colore: r, carica: .clear, pulisci: MTLClearColor(red: 1, green: 0, blue: 1, alpha: 1), nil)
        try disegno(colore: ms, carica: .dontCare, salva: .multisampleResolve, risolvi: r) { enc in
            enc.setRenderPipelineState(pm)
            enc.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: 3)
        }
        riga("risolto", compatti(try byte(r, 4)))
    }

case "gruppo":
    esegui("memoria di gruppo") {
        let leggi = try calcolo("gruppo_leggi")
        let riempi = try calcolo("gruppo_riempi")
        let b1 = try buffer(256 * 4)
        try lancia(leggi, griglia: 256, gruppo: 256, buffers: [b1])
        let b2 = try buffer(256 * 4)
        try lancia(riempi, griglia: 256, gruppo: 256, buffers: [b2])
        let b3 = try buffer(256 * 4)
        try lancia(leggi, griglia: 256, gruppo: 256, buffers: [b3])
        for (nome, b) in [("prima", b1), ("dopo-riempita", b3)] {
            let p = b.contents().bindMemory(to: Float.self, capacity: 256)
            let valori = (0..<256).map { p[$0] }
            riga(nome, "non-zero=\(valori.filter { $0 != 0 }.count) primi=\(valori.prefix(4).map { String(format: "%g", $0) })")
        }
    }

case "simd":
    esegui("simd") {
        let ps = try calcolo("prova_simd")
        let b = try buffer(64 * 8 * 4)
        try lancia(ps, griglia: 64, gruppo: 64, buffers: [b])
        let p = b.contents().bindMemory(to: Float.self, capacity: 64 * 8)
        for l in [0, 1, 2, 3, 30, 31, 32, 33, 63] {
            riga("lane\(l)", (0..<8).map { String(format: "%g", p[l * 8 + $0]) }.joined(separator: ","))
        }
    }

case "filtro":
    // Filtro bilineare tra un texel 0 e uno 1: i pesi mostrano la
    // precisione dell'interpolazione.
    for (pf, nome) in [(MTLPixelFormat.rgba8Unorm, "rgba8"), (.rgba16Float, "rgba16f"), (.rgba32Float, "rgba32f")] {
        esegui(nome) {
            let td = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: pf, width: 2, height: 1, mipmapped: false)
            td.storageMode = .shared
            td.usage = [.shaderRead]
            guard let t = d.makeTexture(descriptor: td) else { throw Errore.m("texture") }
            switch pf {
            case .rgba8Unorm:
                var px: [UInt8] = [0, 0, 0, 0, 255, 255, 255, 255]
                t.replace(region: MTLRegionMake2D(0, 0, 2, 1), mipmapLevel: 0, withBytes: &px, bytesPerRow: 8)
            case .rgba16Float:
                var px: [UInt16] = [0, 0, 0, 0, 0x3c00, 0x3c00, 0x3c00, 0x3c00]
                t.replace(region: MTLRegionMake2D(0, 0, 2, 1), mipmapLevel: 0, withBytes: &px, bytesPerRow: 16)
            default:
                var px: [Float] = [0, 0, 0, 0, 1, 1, 1, 1]
                t.replace(region: MTLRegionMake2D(0, 0, 2, 1), mipmapLevel: 0, withBytes: &px, bytesPerRow: 32)
            }
            let sd = MTLSamplerDescriptor()
            sd.minFilter = .linear
            sd.magFilter = .linear
            guard let s = d.makeSamplerState(descriptor: sd) else { throw Errore.m("campionatore") }
            let b = try buffer(65 * 16)
            try lancia(try calcolo("filtro"), griglia: 65, gruppo: 65, buffers: [b], texture: t, campionatore: s)
            let p = b.contents().bindMemory(to: Float.self, capacity: 65 * 4)
            riga(nome, (0..<65).map { String(format: "%.7g", p[$0 * 4]) }.joined(separator: ","))
        }
    }

default:
    riga("sezione", "sconosciuta")
}
