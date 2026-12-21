/// <reference lib="webworker" />
// Dedicated browser Web Worker hosting the shared Rust calculation core (nookrel_domain.wasm).
// Only spawned when an online workbook is opened; terminated immediately on leave.

interface WasmExports {
  memory: WebAssembly.Memory;
  nk_alloc: (len: number) => number;
  nk_free: (ptr: number, len: number) => void;
  nk_wb_engine_version: () => number;
  nk_wb_eval_json: (ptr: number, len: number) => bigint;
}

let wasmExports: WasmExports | null = null;
let initPromise: Promise<WasmExports> | null = null;

async function ensureWasm(): Promise<WasmExports> {
  if (wasmExports) return wasmExports;
  if (!initPromise) {
    initPromise = (async () => {
      const resp = await fetch("/nookrel_domain.wasm");
      if (!resp.ok) {
        throw new Error(`Failed to fetch /nookrel_domain.wasm: HTTP ${resp.status}`);
      }
      const bytes = await resp.arrayBuffer();
      const { instance } = await WebAssembly.instantiate(bytes, {});
      wasmExports = instance.exports as unknown as WasmExports;
      return wasmExports;
    })().catch((err) => {
      initPromise = null;
      throw err;
    });
  }
  return initPromise;
}

function evalJson(exports: WasmExports, payload: unknown): unknown {
  const encoded = new TextEncoder().encode(JSON.stringify(payload));
  const ptr = exports.nk_alloc(encoded.length);
  new Uint8Array(exports.memory.buffer, ptr, encoded.length).set(encoded);
  const packed = exports.nk_wb_eval_json(ptr, encoded.length);
  exports.nk_free(ptr, encoded.length);
  const outPtr = Number(packed >> 32n);
  const outLen = Number(packed & 0xffffffffn);
  const outBytes = new Uint8Array(exports.memory.buffer, outPtr, outLen).slice();
  exports.nk_free(outPtr, outLen);
  return JSON.parse(new TextDecoder().decode(outBytes));
}

self.onmessage = async (event: MessageEvent<{ id: number; type: string; payload?: unknown }>) => {
  const { id, type, payload } = event.data;
  try {
    const exports = await ensureWasm();
    if (type === "init") {
      self.postMessage({ id, ok: true, engineVersion: exports.nk_wb_engine_version() });
    } else if (type === "eval") {
      const result = evalJson(exports, payload);
      self.postMessage({ id, ok: true, result });
    } else {
      self.postMessage({ id, ok: false, error: `Unknown message type: ${type}` });
    }
  } catch (err) {
    self.postMessage({
      id,
      ok: false,
      error: err instanceof Error ? err.message : String(err),
    });
  }
};
