// Prove di disegno 4x4 per Stambha: cosa contiene un'immagine all'inizio
// di un disegno sulla GPU Apple, e come si comportano fusione e formato XR.
// Uso: prove <numero>  (una prova per processo).
import Foundation
import Metal

enum Errore: Error, CustomStringConvertible {
    case m(String)
    var description: String { if case .m(let s) = self { return s }; return "?" }
}

let solo = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "tutti"
guard let d = MTLCreateSystemDefaultDevice(), let q = d.makeCommandQueue() else {
    print("nessuna GPU")
    exit(0)
}
let src = """
#include <metal_stdlib>
using namespace metal;
struct V { float4 p [[position]]; };
vertex V vs(uint i [[vertex_id]]) {
  float2 t = float2((i << 1) & 2, i & 2);
  V v; v.p = float4(t * 2.0 - 1.0, 0.0, 1.0); return v; }
fragment void leggi(V v [[stage_in]], float4 c0 [[color(0)]], float4 c1 [[color(1)]],
                    device float4 *out [[buffer(0)]]) {
  uint i = uint(v.p.y) * 4 + uint(v.p.x); out[i * 2] = c0; out[i * 2 + 1] = c1; }
struct O { float4 a [[color(0)]]; float4 b [[color(1)]]; };
fragment O scrivi(V v [[stage_in]]) { O o; o.a = float4(1, 0, 1, 1); o.b = float4(0.25, 0.5, 0.75, 1); return o; }
fragment O mezzo(V v [[stage_in]]) { O o; o.a = float4(0.5, 0.5, 0.5, 0.5); o.b = float4(0.5, 0.5, 0.5, 0.5); return o; }
fragment O fondi(V v [[stage_in]], float4 c0 [[color(0)]], float4 c1 [[color(1)]]) {
  O o; float4 s = float4(0.5, 0.5, 0.5, 0.5); o.a = s + c0 * (1 - s.a); o.b = s + c1 * (1 - s.a); return o; }
"""
let lib: MTLLibrary
do {
    lib = try d.makeLibrary(source: src, options: MTLCompileOptions())
} catch {
    print("compilazione fallita: \(error)")
    exit(0)
}

let bgra8 = MTLPixelFormat.bgra8Unorm
let rgba16f = MTLPixelFormat.rgba16Float
let xr = MTLPixelFormat.bgra10_xr

func funzione(_ nome: String) throws -> MTLFunction {
    guard let f = lib.makeFunction(name: nome) else { throw Errore.m("funzione \(nome) assente") }
    return f
}

func pipeline(_ frammento: String, _ formato: MTLPixelFormat, fusione: Bool = false) throws
    -> MTLRenderPipelineState
{
    let pd = MTLRenderPipelineDescriptor()
    pd.vertexFunction = try funzione("vs")
    pd.fragmentFunction = try funzione(frammento)
    for (i, pf) in [formato, rgba16f].enumerated() {
        guard let a = pd.colorAttachments[i] else { continue }
        a.pixelFormat = pf
        if fusione {
            a.isBlendingEnabled = true
            a.sourceRGBBlendFactor = .one
            a.sourceAlphaBlendFactor = .one
            a.destinationRGBBlendFactor = .oneMinusSourceAlpha
            a.destinationAlphaBlendFactor = .oneMinusSourceAlpha
        }
    }
    return try d.makeRenderPipelineState(descriptor: pd)
}

func immagine(_ formato: MTLPixelFormat, memoryless: Bool) throws -> MTLTexture {
    let td = MTLTextureDescriptor.texture2DDescriptor(
        pixelFormat: formato, width: 4, height: 4, mipmapped: false)
    td.usage = memoryless ? [.renderTarget] : [.renderTarget, .shaderRead]
    td.storageMode = memoryless ? .memoryless : .private
    guard let t = d.makeTexture(descriptor: td) else {
        throw Errore.m("immagine \(formato.rawValue) non creata")
    }
    return t
}

// Un disegno: carica (load) le due immagini come detto, esegue il frammento,
// salva la prima (e la seconda se non è memoryless).
func disegno(
    _ ps: MTLRenderPipelineState, _ t0: MTLTexture, _ l0: MTLLoadAction,
    _ t1: MTLTexture, _ l1: MTLLoadAction, _ buffer: MTLBuffer?
) throws {
    let rp = MTLRenderPassDescriptor()
    rp.colorAttachments[0].texture = t0
    rp.colorAttachments[0].loadAction = l0
    rp.colorAttachments[0].storeAction = .store
    rp.colorAttachments[1].texture = t1
    rp.colorAttachments[1].loadAction = l1
    rp.colorAttachments[1].storeAction = t1.storageMode == .memoryless ? .dontCare : .store
    guard let cb = q.makeCommandBuffer(), let enc = cb.makeRenderCommandEncoder(descriptor: rp)
    else { throw Errore.m("comandi non creati") }
    enc.setRenderPipelineState(ps)
    if let b = buffer { enc.setFragmentBuffer(b, offset: 0, index: 0) }
    enc.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: 3)
    enc.endEncoding()
    cb.commit()
    cb.waitUntilCompleted()
    if let e = cb.error { throw Errore.m("esecuzione: \(e.localizedDescription)") }
}

func nuovoBuffer() throws -> MTLBuffer {
    guard let b = d.makeBuffer(length: 16 * 2 * 16, options: .storageModeShared) else {
        throw Errore.m("buffer non creato")
    }
    return b
}

func letto(_ b: MTLBuffer) -> String {
    Data(bytes: b.contents(), count: b.length).base64EncodedString()
}

func prova(_ nome: String, _ f: () throws -> String) {
    guard solo == "tutti" || nome.split(separator: " ").first.map(String.init) == solo else {
        return
    }
    do { let r = try f(); print("\(nome) = \(r)") } catch { print("\(nome) = (non riuscita: \(error))") }
}

func fusioni(_ formato: MTLPixelFormat, _ frammento: String, _ blending: Bool) throws -> String {
    let ps = try pipeline(frammento, formato, fusione: blending)
    let wps = try pipeline("scrivi", formato)
    let rps = try pipeline("leggi", formato)
    let t0 = try immagine(formato, memoryless: false)
    let t1 = try immagine(rgba16f, memoryless: false)
    try disegno(wps, t0, .clear, t1, .clear, nil)
    try disegno(ps, t0, .load, t1, .load, nil)
    let b = try nuovoBuffer()
    try disegno(rps, t0, .load, t1, .load, b)
    return letto(b)
}

prova("1 nuova+memoryless dontcare") {
    let b = try nuovoBuffer()
    try disegno(
        try pipeline("leggi", bgra8), try immagine(bgra8, memoryless: false), .dontCare,
        try immagine(rgba16f, memoryless: true), .dontCare, b)
    return letto(b)
}
prova("2 dopo-un-disegno dontcare") {
    try disegno(
        try pipeline("scrivi", bgra8), try immagine(bgra8, memoryless: false), .clear,
        try immagine(rgba16f, memoryless: true), .clear, nil)
    let b = try nuovoBuffer()
    try disegno(
        try pipeline("leggi", bgra8), try immagine(bgra8, memoryless: false), .dontCare,
        try immagine(rgba16f, memoryless: true), .dontCare, b)
    return letto(b)
}
prova("3 nuova load") {
    let b = try nuovoBuffer()
    try disegno(
        try pipeline("leggi", bgra8), try immagine(bgra8, memoryless: false), .load,
        try immagine(rgba16f, memoryless: false), .load, b)
    return letto(b)
}
prova("4 stessa-immagine dontcare") {
    let t0 = try immagine(bgra8, memoryless: false)
    let t1 = try immagine(rgba16f, memoryless: false)
    try disegno(try pipeline("scrivi", bgra8), t0, .clear, t1, .clear, nil)
    let b = try nuovoBuffer()
    try disegno(try pipeline("leggi", bgra8), t0, .dontCare, t1, .dontCare, b)
    return letto(b)
}
prova("5 xr nuova load") {
    let b = try nuovoBuffer()
    try disegno(
        try pipeline("leggi", xr), try immagine(xr, memoryless: false), .load,
        try immagine(rgba16f, memoryless: true), .dontCare, b)
    return letto(b)
}
prova("6 xr scritto poi letto") {
    let t0 = try immagine(xr, memoryless: false)
    try disegno(
        try pipeline("scrivi", xr), t0, .clear, try immagine(rgba16f, memoryless: true), .clear, nil)
    let b = try nuovoBuffer()
    try disegno(
        try pipeline("leggi", xr), t0, .load, try immagine(rgba16f, memoryless: true), .dontCare, b)
    return letto(b)
}
prova("7 memoryless clear") {
    let b = try nuovoBuffer()
    try disegno(
        try pipeline("leggi", bgra8), try immagine(bgra8, memoryless: false), .clear,
        try immagine(rgba16f, memoryless: true), .clear, b)
    return letto(b)
}
prova("8 blending bgra8") { try fusioni(bgra8, "mezzo", true) }
prova("9 blending xr") { try fusioni(xr, "mezzo", true) }
prova("10 fusione dal frammento xr") { try fusioni(xr, "fondi", false) }
