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

async function instantiateWorkbookWasm(): Promise<WebAssembly.Instance> {
  if (typeof WebAssembly.instantiateStreaming === "function") {
    try {
      const streamed = await WebAssembly.instantiateStreaming(fetch("/nookrel_domain.wasm"), {});
      return streamed.instance;
    } catch {
      // Fallback when server omits application/wasm MIME header or streaming fails
    }
  }
  const resp = await fetch("/nookrel_domain.wasm");
  if (!resp.ok) {
    throw new Error(`Failed to fetch /nookrel_domain.wasm: HTTP ${resp.status}`);
  }
  const bytes = await resp.arrayBuffer();
  const { instance } = await WebAssembly.instantiate(bytes, {});
  return instance;
}

async function ensureWasm(): Promise<WasmExports> {
  if (wasmExports) return wasmExports;
  if (!initPromise) {
    initPromise = (async () => {
      const instance = await instantiateWorkbookWasm();
      wasmExports = instance.exports as unknown as WasmExports;
      return wasmExports;
    })().catch((err) => {
      initPromise = null;
      throw err;
    });
  }
  return initPromise;
}

export function unpackWasmPtrLen(packed: bigint): { outPtr: number; outLen: number } {
  const unsigned = BigInt.asUintN(64, packed);
  return {
    outPtr: Number(unsigned >> 32n),
    outLen: Number(unsigned & 0xffffffffn),
  };
}

function evalJson(exports: WasmExports, payload: unknown): unknown {
  const encoded = new TextEncoder().encode(JSON.stringify(payload));
  const ptr = exports.nk_alloc(encoded.length);
  let packed: bigint;
  try {
    new Uint8Array(exports.memory.buffer, ptr, encoded.length).set(encoded);
    packed = exports.nk_wb_eval_json(ptr, encoded.length);
  } finally {
    exports.nk_free(ptr, encoded.length);
  }
  const { outPtr, outLen } = unpackWasmPtrLen(packed);
  let outBytes: Uint8Array;
  try {
    outBytes = new Uint8Array(exports.memory.buffer, outPtr, outLen).slice();
  } finally {
    exports.nk_free(outPtr, outLen);
  }
  return JSON.parse(new TextDecoder().decode(outBytes));
}

if (typeof self !== "undefined" && typeof self.postMessage === "function") {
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
}
