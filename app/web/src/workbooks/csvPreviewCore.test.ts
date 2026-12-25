import { describe, expect, it, vi } from "vitest";
import { decodeCsvBytesOnce, parseCsvPreviewLazy, previewCsvBytes } from "./csvPreviewCore";

describe("csvPreviewCore single-decode & lazy row-capped parser", () => {
  it("decodes UTF-8 and UTF-8-BOM buffers in a single TextDecoder.decode pass", () => {
    const decodeSpy = vi.spyOn(TextDecoder.prototype, "decode");
    try {
      const utf8Bytes = new TextEncoder().encode("Code,City\n00123,Beijing");
      const res1 = decodeCsvBytesOnce(utf8Bytes);
      expect(res1.encoding).toBe("utf-8");
      expect(res1.text).toBe("Code,City\n00123,Beijing");
      expect(decodeSpy).toHaveBeenCalledTimes(1);

      decodeSpy.mockClear();
      const bomBytes = new Uint8Array([0xef, 0xbb, 0xbf, ...utf8Bytes]);
      const res2 = decodeCsvBytesOnce(bomBytes);
      expect(res2.encoding).toBe("utf-8-bom");
      expect(res2.text).toBe("Code,City\n00123,Beijing");
      expect(decodeSpy).toHaveBeenCalledTimes(1);
    } finally {
      decodeSpy.mockRestore();
    }
  });

  it("falls back cleanly to GB18030 for non-UTF-8 Chinese CSV bytes", () => {
    // "编号,城市\n001,北京" in GB18030:
    // 编=B1E0 号=BAC5 ,=2C 城=B3C7 市=CAD0 \n=0A 001=303031 ,=2C 北=B1B1 京=BEA9
    const gbBytes = new Uint8Array([
      0xb1, 0xe0, 0xba, 0xc5, 0x2c, 0xb3, 0xc7, 0xca, 0xd0, 0x0a,
      0x30, 0x30, 0x31, 0x2c, 0xb1, 0xb1, 0xbe, 0xa9,
    ]);
    const preview = previewCsvBytes(gbBytes);
    expect(preview.detected_encoding).toBe("gb18030");
    expect(preview.delimiter).toBe(",");
    expect(preview.total_rows).toBe(2);
    expect(preview.preview_rows).toEqual([
      ["编号", "城市"],
      ["001", "北京"],
    ]);
  });

  it("lazily caps preview_rows at maxPreviewRows while counting total_rows across quoted newlines", () => {
    const lines: string[] = ["ColA;ColB;ColC"];
    for (let i = 1; i <= 150; i++) {
      if (i % 10 === 0) {
        lines.push(`"${String(i).padStart(4, "0")}";"Multi\nLine ""${i}""";Val${i}`);
      } else {
        lines.push(`${String(i).padStart(4, "0")};Row${i};Val${i}`);
      }
    }
    const raw = `${lines.join("\r\n")}\r\n`;
    const preview = previewCsvBytes(new TextEncoder().encode(raw), undefined, 20);
    expect(preview.delimiter).toBe(";");
    expect(preview.total_rows).toBe(151);
    expect(preview.preview_rows).toHaveLength(20);
    expect(preview.preview_rows[0]).toEqual(["ColA", "ColB", "ColC"]);
    expect(preview.preview_rows[10]).toEqual(["0010", 'Multi\nLine "10"', "Val10"]);
  });

  it("handles empty input cleanly", () => {
    expect(parseCsvPreviewLazy("", ",")).toEqual({
      total_rows: 0,
      preview_rows: [],
    });
  });
});
