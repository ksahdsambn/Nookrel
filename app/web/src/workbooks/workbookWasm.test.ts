// @ts-expect-error node builtin available in vitest runtime
import fs from "node:fs";
// @ts-expect-error node builtin available in vitest runtime
import path from "node:path";
import { describe, expect, it } from "vitest";
import { unpackWasmPtrLen } from "./workbookCalc.worker";

interface WasmExports {
  memory: WebAssembly.Memory;
  nk_alloc: (len: number) => number;
  nk_free: (ptr: number, len: number) => void;
  nk_wb_engine_version: () => number;
  nk_wb_eval_json: (ptr: number, len: number) => bigint;
}

describe("T082 shared Rust/WASM workbook calculation core", () => {
  it("evaluates arithmetic, 1900/1904 dates, and errors identically to native Rust", async () => {
    const wasmBytes = fs.readFileSync(path.resolve("public/nookrel_domain.wasm"));
    const { instance } = await WebAssembly.instantiate(wasmBytes, {});
    const exp = instance.exports as unknown as WasmExports;

    expect(exp.nk_wb_engine_version()).toBe(1);

    const runEval = (req: unknown) => {
      const encoded = new TextEncoder().encode(JSON.stringify(req));
      const ptr = exp.nk_alloc(encoded.length);
      let packed: bigint;
      try {
        new Uint8Array(exp.memory.buffer, ptr, encoded.length).set(encoded);
        packed = exp.nk_wb_eval_json(ptr, encoded.length);
      } finally {
        exp.nk_free(ptr, encoded.length);
      }
      const { outPtr, outLen } = unpackWasmPtrLen(packed);
      let outBytes: Uint8Array;
      try {
        outBytes = new Uint8Array(exp.memory.buffer, outPtr, outLen).slice();
      } finally {
        exp.nk_free(outPtr, outLen);
      }
      return JSON.parse(new TextDecoder().decode(outBytes));
    };

    const res = runEval({
      date_system: "1900",
      fixed_clock_serial: 46371,
      sheets: [
        {
          name: "Sheet1",
          cells: [
            { row: 0, col: 0, raw: "10" },
            { row: 0, col: 1, raw: "20.5" },
            { row: 0, col: 2, formula: "=A1+B1*2" },
            { row: 0, col: 3, formula: "=10/0" },
            { row: 0, col: 4, formula: "=IFERROR(D1,99)" },
            { row: 0, col: 5, formula: "=DATE(2026,12,15)" },
          ],
        },
      ],
    });
    expect(res.cells[2].value.value).toBe(51);
    expect(res.cells[3].value.value).toBe("#DIV/0!");
    expect(res.cells[4].value.value).toBe(99);
    expect(res.cells[5].value.value).toBe(46371);

    const res1904 = runEval({
      date_system: "1904",
      sheets: [{ name: "D1904", cells: [{ row: 0, col: 0, formula: "=DATE(2026,12,15)" }] }],
    });
    expect(res1904.cells[0].value.value).toBe(44909);

    // T086: named ranges, structured table refs & circular reference detection in WASM
    const resRefs = runEval({
      date_system: "1900",
      named_ranges: [
        { name: "TaxRate", ref_expr: "=Params!$A$1" },
        { name: "Amounts", ref_expr: "=Orders!$B$2:$B$3" },
      ],
      tables: [
        {
          name: "Orders",
          sheet: "Orders",
          r1: 0,
          c1: 0,
          r2: 2,
          c2: 2,
          columns: ["Item", "Amount", "Total"],
          has_header: true,
        },
      ],
      sheets: [
        { name: "Params", cells: [{ row: 0, col: 0, raw: "0.1" }] },
        {
          name: "Orders",
          cells: [
            { row: 0, col: 0, raw: "Item" },
            { row: 0, col: 1, raw: "Amount" },
            { row: 0, col: 2, raw: "Total" },
            { row: 1, col: 0, raw: "CPU" },
            { row: 1, col: 1, raw: "100" },
            { row: 1, col: 2, formula: "=Orders[@Amount]*(1+TaxRate)" },
            { row: 2, col: 0, raw: "RAM" },
            { row: 2, col: 1, raw: "200" },
            { row: 2, col: 2, formula: "=Orders[@Amount]*(1+TaxRate)" },
          ],
        },
        {
          name: "Summary",
          cells: [
            { row: 0, col: 0, formula: "=SUM(Amounts)" },
            { row: 0, col: 1, formula: "=SUM(Orders[Total])" },
            { row: 1, col: 0, formula: "=B2+1" },
            { row: 1, col: 1, formula: "=A2+1" },
          ],
        },
      ],
    });
    const byKey = new Map<string, { value: { value: unknown } }>(
      resRefs.cells.map((c: { sheet: string; address: string; value: { value: unknown } }) => [
        `${c.sheet}!${c.address}`,
        c,
      ])
    );
    expect(byKey.get("Orders!C2")?.value.value).toBeCloseTo(110, 6);
    expect(byKey.get("Summary!A1")?.value.value).toBeCloseTo(300, 6);
    expect(byKey.get("Summary!B1")?.value.value).toBeCloseTo(330, 6);
    expect(resRefs.cycles.length).toBeGreaterThan(0);

    // T087: ref_01_conditional_stats pre & post exact WASM parity
    const baseCells = [
      { row: 1, col: 0, raw: "Eng" }, { row: 1, col: 1, raw: "East" }, { row: 1, col: 2, raw: "92" }, { row: 1, col: 3, raw: "120.5" }, { row: 1, col: 4, raw: "TRUE" },
      { row: 2, col: 0, raw: "Eng" }, { row: 2, col: 1, raw: "West" }, { row: 2, col: 2, raw: "78" }, { row: 2, col: 3, raw: "80.25" }, { row: 2, col: 4, raw: "TRUE" },
      { row: 3, col: 0, raw: "Ops" }, { row: 3, col: 1, raw: "East" }, { row: 3, col: 2, raw: "65" }, { row: 3, col: 3, raw: "200" }, { row: 3, col: 4, raw: "FALSE" },
      { row: 4, col: 0, raw: "Ops" }, { row: 4, col: 1, raw: "East" }, { row: 4, col: 2, raw: "88" }, { row: 4, col: 3, raw: "150.75" }, { row: 4, col: 4, raw: "TRUE" },
      { row: 5, col: 0, raw: "Fin" }, { row: 5, col: 1, raw: "West" }, { row: 5, col: 2, raw: "50" }, { row: 5, col: 3, raw: "95" }, { row: 5, col: 4, raw: "TRUE" },
      { row: 6, col: 0, raw: "Eng" }, { row: 6, col: 1, raw: "East" }, { row: 6, col: 3, raw: "60" }, { row: 6, col: 4, raw: "TRUE" },
      { row: 1, col: 7, formula: '=IF(C2>=90,"A",IF(C2>=75,"B",IF(C2>=60,"C","D")))' },
      { row: 2, col: 7, formula: '=IF(C6>=90,"A",IF(C6>=75,"B",IF(C6>=60,"C","D")))' },
      { row: 3, col: 7, formula: '=IFS(C3>=90,"A",C3>=75,"B",C3>=60,"C",TRUE,"D")' },
      { row: 13, col: 7, formula: '=SUMIFS(D2:D7,A2:A7,"Eng",B2:B7,"East")' },
      { row: 14, col: 7, formula: '=COUNTIFS(A2:A7,"Eng",E2:E7,TRUE)' },
      { row: 15, col: 7, formula: '=AVERAGEIFS(D2:D7,B2:B7,"East",E2:E7,TRUE)' },
      { row: 16, col: 7, formula: '=SUMPRODUCT((A2:A7="Eng")*D2:D7)' },
      { row: 17, col: 7, formula: "=SUBTOTAL(9,D2:D7)" },
      { row: 18, col: 7, formula: "=SUBTOTAL(109,D2:D7)" },
      { row: 19, col: 7, formula: "=SUBTOTAL(103,A2:A7)" },
      { row: 20, col: 7, formula: "=SUBTOTAL(101,D2:D7)" },
    ];
    const condPre = runEval({
      date_system: "1900",
      sheets: [{ name: "CondStats", hidden_rows: [3], cells: baseCells }],
    });
    const mPre = new Map<string, { value: { value: unknown } }>(
      condPre.cells.map((c: { address: string; value: { value: unknown } }) => [c.address, c])
    );
    expect(mPre.get("H2")?.value.value).toBe("A");
    expect(mPre.get("H4")?.value.value).toBe("B");
    expect(mPre.get("H14")?.value.value).toBeCloseTo(180.5, 9);
    expect(mPre.get("H15")?.value.value).toBe(3);
    expect(mPre.get("H16")?.value.value).toBeCloseTo(110.41666666666667, 9);
    expect(mPre.get("H17")?.value.value).toBeCloseTo(260.75, 9);
    expect(mPre.get("H18")?.value.value).toBeCloseTo(706.5, 9);
    expect(mPre.get("H19")?.value.value).toBeCloseTo(506.5, 9);
    expect(mPre.get("H20")?.value.value).toBe(5);
    expect(mPre.get("H21")?.value.value).toBeCloseTo(101.3, 9);

    // T088: ref_02_lookup_dynarray WASM parity (XLOOKUP/VLOOKUP/INDEX/MATCH/FILTER/SORT/UNIQUE/SEQUENCE/#SPILL!)
    const dynRes = runEval({
      date_system: "1900",
      named_ranges: [
        { name: "SkuCodes", ref_expr: "=Catalog!$A$2:$A$6" },
        { name: "SkuNames", ref_expr: "=Catalog!$B$2:$B$6" },
        { name: "SkuPrices", ref_expr: "=Catalog!$C$2:$C$6" },
        { name: "CatalogTable", ref_expr: "=Catalog!$A$2:$C$6" },
      ],
      sheets: [
        {
          name: "Catalog",
          cells: [
            { row: 1, col: 0, raw: "A100" }, { row: 1, col: 1, raw: "服务器节点" }, { row: 1, col: 2, raw: "120" },
            { row: 2, col: 0, raw: "B200" }, { row: 2, col: 1, raw: "对象存储" }, { row: 2, col: 2, raw: "45.5" },
            { row: 3, col: 0, raw: "C300" }, { row: 3, col: 1, raw: "带宽包" }, { row: 3, col: 2, raw: "88" },
            { row: 4, col: 0, raw: "D400" }, { row: 4, col: 1, raw: "对象存储" }, { row: 4, col: 2, raw: "45.5" },
            { row: 5, col: 0, raw: "E500" }, { row: 5, col: 1, raw: "备份空间" }, { row: 5, col: 2, raw: "30" },
          ],
        },
        {
          name: "LookupDyn",
          cells: [
            { row: 1, col: 1, formula: '=XLOOKUP("C300",SkuCodes,SkuPrices,"MISSING")' },
            { row: 3, col: 1, formula: '=XLOOKUP("对象存储",SkuNames,SkuCodes,"NONE",0,-1)' },
            { row: 4, col: 1, formula: '=VLOOKUP("B200",CatalogTable,3,FALSE)' },
            { row: 6, col: 1, formula: '=INDEX(SkuNames,MATCH("E500",SkuCodes,0))' },
            { row: 1, col: 3, formula: '=FILTER(SkuCodes,SkuPrices>=50,"EMPTY")' },
            { row: 1, col: 5, formula: "=SORT(SkuPrices,1,-1)" },
            { row: 1, col: 7, formula: "=UNIQUE(SkuNames)" },
            { row: 1, col: 9, formula: "=SEQUENCE(3,2,10,5)" },
            { row: 1, col: 12, formula: "=SEQUENCE(3,1,1,1)" },
            { row: 2, col: 12, raw: "BLOCKER" },
          ],
        },
      ],
    });
    const dMap = new Map<string, { value: { value: unknown } }>(
      dynRes.cells
        .filter((c: { sheet: string }) => c.sheet === "LookupDyn")
        .map((c: { address: string; value: { value: unknown } }) => [c.address, c])
    );
    expect(dMap.get("B2")?.value.value).toBe(88);
    expect(dMap.get("B4")?.value.value).toBe("D400");
    expect(dMap.get("B5")?.value.value).toBe(45.5);
    expect(dMap.get("B7")?.value.value).toBe("备份空间");
    expect(dMap.get("D2")?.value.value).toBe("A100");
    expect(dMap.get("D3")?.value.value).toBe("C300");
    expect(dMap.get("F2")?.value.value).toBe(120);
    expect(dMap.get("H5")?.value.value).toBe("备份空间");
    expect(dMap.get("K4")?.value.value).toBe(35);
    expect(dMap.get("M2")?.value.value).toBe("#SPILL!");

    // T089: ref_03_text_date_1900 & ref_04_date_1904 WASM parity
    const td1900 = runEval({
      date_system: "1900",
      sheets: [
        {
          name: "TextDate1900",
          cells: [
            { row: 0, col: 1, formula: "=DATE(2024,1,31)" },
            { row: 1, col: 1, formula: "=DATE(2025,12,31)" },
            { row: 2, col: 1, formula: "=DATE(2026,1,1)" },
            { row: 3, col: 1, raw: "1234.5" },
            { row: 4, col: 1, raw: "北京" },
            { row: 6, col: 1, raw: "Shanghai" },
            { row: 1, col: 4, formula: '=TEXT(B4,"$#,##0.00")' },
            { row: 2, col: 4, formula: '=TEXT(B2,"yyyy-mm-dd")' },
            { row: 3, col: 4, formula: '=TEXTJOIN(" / ",TRUE,B5:B7)' },
            { row: 5, col: 4, formula: "=DAYS(B2,B1)" },
            { row: 6, col: 4, formula: '=DATEDIF(B1,B2,"M")' },
            { row: 7, col: 4, formula: "=EOMONTH(B1,1)" },
            { row: 9, col: 4, formula: "=WORKDAY(DATE(2025,12,30),3,B3:B3)" },
            { row: 10, col: 4, formula: "=NETWORKDAYS(DATE(2025,12,29),DATE(2026,1,5),B3:B3)" },
          ],
        },
      ],
    });
    const m3 = new Map<string, { value: { value: unknown } }>(
      td1900.cells.map((c: { address: string; value: { value: unknown } }) => [c.address, c])
    );
    expect(m3.get("E2")?.value.value).toBe("$1,234.50");
    expect(m3.get("E3")?.value.value).toBe("2025-12-31");
    expect(m3.get("E4")?.value.value).toBe("北京 / Shanghai");
    expect(m3.get("E6")?.value.value).toBe(700);
    expect(m3.get("E7")?.value.value).toBe(23);
    expect(m3.get("E8")?.value.value).toBe(45351);
    expect(m3.get("E10")?.value.value).toBe(46027);
    expect(m3.get("E11")?.value.value).toBe(5);

    const td1904 = runEval({
      date_system: "1904",
      sheets: [
        {
          name: "Date1904",
          cells: [
            { row: 0, col: 1, formula: "=DATE(2024,1,31)" },
            { row: 1, col: 1, formula: "=DATE(2025,12,31)" },
            { row: 2, col: 1, formula: "=DATE(2026,12,15)" },
            { row: 2, col: 4, formula: "=EOMONTH(B1,1)" },
            { row: 4, col: 4, formula: "=WORKDAY(B2,2)" },
            { row: 6, col: 4, formula: '=TEXT(B3,"yyyy-mm-dd")' },
          ],
        },
      ],
    });
    const m4 = new Map<string, { value: { value: unknown } }>(
      td1904.cells.map((c: { address: string; value: { value: unknown } }) => [c.address, c])
    );
    expect(m4.get("E3")?.value.value).toBe(43889);
    expect(m4.get("E5")?.value.value).toBe(44562);
    expect(m4.get("E7")?.value.value).toBe("2026-12-15");

    // T090: ref_05_numeric_financial_composite WASM parity (ROUND/PMT/NPV/IRR/#NUM!/LET)
    const finRes = runEval({
      date_system: "1900",
      sheets: [
        {
          name: "FinComp",
          cells: [
            { row: 1, col: 0, raw: "-10000" }, { row: 2, col: 0, raw: "3000" }, { row: 3, col: 0, raw: "4200" }, { row: 4, col: 0, raw: "6800" }, { row: 5, col: 0, raw: "2500" },
            { row: 1, col: 1, raw: "1000" }, { row: 2, col: 1, raw: "2000" }, { row: 3, col: 1, raw: "3000" }, { row: 4, col: 1, raw: "4000" }, { row: 5, col: 1, raw: "5000" },
            { row: 1, col: 2, raw: "0.08" }, { row: 2, col: 2, raw: "12" }, { row: 3, col: 2, raw: "100000" },
            { row: 1, col: 7, formula: "=ROUND(1234.565,2)" },
            { row: 4, col: 7, formula: "=PMT(C2/12,C3*5,C4)" },
            { row: 5, col: 7, formula: "=NPV(C2,A3:A6)+A2" },
            { row: 6, col: 7, formula: "=IRR(A2:A6)" },
            { row: 7, col: 7, formula: "=IRR(B2:B6)" },
            { row: 8, col: 7, formula: "=LET(r,C2/12,n,C3*5,p,PMT(r,n,C4),ROUND(ABS(p)*n-C4,2))" },
          ],
        },
      ],
    });
    const m5 = new Map<string, { value: { value: unknown } }>(
      finRes.cells.map((c: { address: string; value: { value: unknown } }) => [c.address, c])
    );
    expect(m5.get("H2")?.value.value).toBeCloseTo(1234.57, 9);
    expect(m5.get("H5")?.value.value).toBeCloseTo(-2027.6394288413683, 8);
    expect(m5.get("H6")?.value.value).toBeCloseTo(3614.2346939735526, 8);
    expect(m5.get("H7")?.value.value).toBeCloseTo(0.2279812928274545, 8);
    expect(m5.get("H8")?.value.value).toBe("#NUM!");
    expect(m5.get("H9")?.value.value).toBeCloseTo(21658.37, 8);
  });

  it("unpacks signed i64 return values with high-bit pointers safely via BigInt.asUintN(64)", () => {
    // Simulate a WASM i64 return where outPtr = 0x8000_0100 (MSB set -> negative signed bigint) and outLen = 512
    const rawUnsigned = (0x80000100n << 32n) | 512n;
    const signedI64 = BigInt.asIntN(64, rawUnsigned);
    expect(signedI64).toBeLessThan(0n);
    const { outPtr, outLen } = unpackWasmPtrLen(signedI64);
    expect(outPtr).toBe(0x80000100);
    expect(outLen).toBe(512);
  });
});
