import { Schema } from "prosemirror-model";
import { EditorState, TextSelection } from "prosemirror-state";
import { describe, expect, it } from "vitest";
import { loadFeatureCatalog } from "../i18n/feature";
import {
  blocksToPmJson,
  pmDocToBlocks,
  resolveCursorBlockInsertion,
  sanitizeImageSrc,
  sanitizeLinkHref,
  shouldOpenSlashMenu,
  type DocBlockDTO,
} from "./prosemirrorHelpers";

function createTestSchema(): Schema {
  const blockUidAttr = { default: "" };
  return new Schema({
    nodes: {
      doc: { content: "block+" },
      paragraph: {
        group: "block",
        content: "inline*",
        attrs: { block_uid: blockUidAttr },
        toDOM: () => ["p", 0],
      },
      heading: {
        group: "block",
        content: "inline*",
        attrs: { level: { default: 1 }, block_uid: blockUidAttr },
        toDOM: (n) => [`h${n.attrs.level || 1}`, 0],
      },
      blockquote: {
        group: "block",
        content: "block+",
        attrs: { block_uid: blockUidAttr },
        toDOM: () => ["blockquote", 0],
      },
      code_block: {
        group: "block",
        content: "text*",
        marks: "",
        code: true,
        attrs: { language: { default: "text" }, block_uid: blockUidAttr },
        toDOM: () => ["pre", ["code", 0]],
      },
      horizontal_rule: {
        group: "block",
        atom: true,
        attrs: { block_uid: blockUidAttr },
        toDOM: () => ["hr"],
      },
      list_item: {
        content: "inline*",
        defining: true,
        toDOM: () => ["li", 0],
      },
      bullet_list: {
        group: "block",
        content: "list_item+",
        attrs: { block_uid: blockUidAttr },
        toDOM: () => ["ul", 0],
      },
      ordered_list: {
        group: "block",
        content: "list_item+",
        attrs: { block_uid: blockUidAttr },
        toDOM: () => ["ol", 0],
      },
      task_item: {
        content: "inline*",
        defining: true,
        attrs: { checked: { default: false } },
        toDOM: () => ["li", 0],
      },
      task_list: {
        group: "block",
        content: "task_item+",
        attrs: { block_uid: blockUidAttr },
        toDOM: () => ["ul", 0],
      },
      table_cell: {
        content: "inline*",
        isolating: true,
        toDOM: () => ["td", 0],
      },
      table_row: {
        content: "table_cell+",
        toDOM: () => ["tr", 0],
      },
      simple_table: {
        group: "block",
        content: "table_row+",
        attrs: { block_uid: blockUidAttr },
        toDOM: () => ["table", ["tbody", 0]],
      },
      image: {
        group: "block",
        atom: true,
        attrs: {
          file_uid: { default: "" },
          alt: { default: "" },
          src: { default: "" },
          block_uid: blockUidAttr,
        },
        toDOM: () => ["figure"],
      },
      attachment: {
        group: "block",
        atom: true,
        attrs: {
          file_uid: { default: "" },
          file_name: { default: "" },
          block_uid: blockUidAttr,
        },
        toDOM: () => ["div"],
      },
      text: { group: "inline" },
    },
    marks: {
      link: {
        attrs: { href: { default: "" } },
        inclusive: false,
        toDOM: (n) => ["a", { href: n.attrs.href }, 0],
      },
    },
  });
}

describe("ProseMirror editable structured blocks, cursor insertion & slash trigger (P0-5)", () => {
  it("round-trips editable bullet_list, ordered_list, task_list, and simple_table 100% compatibly with backend JSON and supports inline text edits", () => {
    const schema = createTestSchema();
    const initial: DocBlockDTO[] = [
      {
        block_uid: "blk-b1",
        block_type: "bullet_list",
        attrs: { items: ["First point", "Second point"] },
        content: [],
      },
      {
        block_uid: "blk-o1",
        block_type: "ordered_list",
        attrs: { items: ["Step A", "Step B"] },
        content: [],
      },
      {
        block_uid: "blk-t1",
        block_type: "task_list",
        attrs: {
          items: [
            { text: "Write tests", checked: false },
            { text: "Ship release", checked: true },
          ],
        },
        content: [],
      },
      {
        block_uid: "blk-tbl1",
        block_type: "simple_table",
        attrs: {
          rows: [
            ["Name", "Amount"],
            ["Server", "$30"],
          ],
        },
        content: [],
      },
    ];

    const docNode = schema.nodeFromJSON(blocksToPmJson(initial));
    // Verify none of the structured list/table nodes are atom nodes!
    expect(docNode.child(0).isAtom).toBe(false);
    expect(docNode.child(1).isAtom).toBe(false);
    expect(docNode.child(2).isAtom).toBe(false);
    expect(docNode.child(3).isAtom).toBe(false);

    // Round-trip back to backend DTO
    expect(pmDocToBlocks(docNode)).toEqual(initial);

    // Edit text directly inside bullet_list item 1 via a real ProseMirror transaction
    let state = EditorState.create({ doc: docNode });
    state = state.apply(state.tr.insertText("Edited: ", 2));
    const afterEdit = pmDocToBlocks(state.doc);
    expect(afterEdit[0]).toEqual({
      block_uid: "blk-b1",
      block_type: "bullet_list",
      attrs: { items: ["Edited: First point", "Second point"] },
      content: [],
    });
  });

  it("inserts new blocks at the current cursor block position instead of hardcoded doc end", () => {
    const schema = createTestSchema();
    const blocks: DocBlockDTO[] = [
      {
        block_uid: "blk-first",
        block_type: "paragraph",
        attrs: {},
        content: [{ type: "text", text: "Paragraph 1" }],
      },
      {
        block_uid: "blk-second",
        block_type: "paragraph",
        attrs: {},
        content: [{ type: "text", text: "Paragraph 2" }],
      },
      {
        block_uid: "blk-third",
        block_type: "paragraph",
        attrs: {},
        content: [{ type: "text", text: "Paragraph 3" }],
      },
    ];
    const doc = schema.nodeFromJSON(blocksToPmJson(blocks));
    // Put cursor inside the FIRST paragraph (position 3), NOT at end of doc!
    let state = EditorState.create({
      doc,
      selection: TextSelection.create(doc, 3),
    });

    const target = resolveCursorBlockInsertion(state);
    expect(target.replacedCurrentBlock).toBe(false);
    // Insert a bullet list at `target.from`
    const newList = schema.nodeFromJSON(
      blocksToPmJson([
        {
          block_uid: "blk-inserted",
          block_type: "bullet_list",
          attrs: { items: ["Item 1"] },
          content: [],
        },
      ]),
    ).child(0);
    state = state.apply(state.tr.replaceWith(target.from, target.to, newList));

    const out = pmDocToBlocks(state.doc);
    expect(out.map((b) => b.block_uid)).toEqual([
      "blk-first",
      "blk-inserted",
      "blk-second",
      "blk-third",
    ]);
  });

  it("uses localized English and Chinese default block placeholders without leaking Chinese into English mode", async () => {
    const docsEn = await loadFeatureCatalog("docs", "en");
    const placeholderKeys = [
      "docs.default_bullet_1",
      "docs.default_bullet_2",
      "docs.default_step_1",
      "docs.default_step_2",
      "docs.default_task_1",
      "docs.default_table_col_1",
      "docs.default_table_col_2",
      "docs.default_table_val_1",
      "docs.default_table_val_2",
    ];
    for (const k of placeholderKeys) {
      expect(docsEn[k]).toBeTruthy();
      expect(/[\u4e00-\u9fff]/.test(docsEn[k]!)).toBe(false);
    }
  });

  it("opens slash menu ONLY at empty block start or after whitespace, never mid-word or inside URLs/code/links", () => {
    expect(
      shouldOpenSlashMenu({
        editable: true,
        selectionEmpty: true,
        inCodeBlock: false,
        hasLinkMark: false,
        textBeforeCursorInBlock: "",
      }),
    ).toBe(true);

    expect(
      shouldOpenSlashMenu({
        editable: true,
        selectionEmpty: true,
        inCodeBlock: false,
        hasLinkMark: false,
        textBeforeCursorInBlock: "Hello ",
      }),
    ).toBe(true);

    // Mid-word or URL/path/date must NOT trigger slash menu!
    for (const text of ["http:", "https:/", "https://nookrel.com", "word", "2026", "/api"]) {
      expect(
        shouldOpenSlashMenu({
          editable: true,
          selectionEmpty: true,
          inCodeBlock: false,
          hasLinkMark: false,
          textBeforeCursorInBlock: text,
        }),
      ).toBe(false);
    }

    expect(
      shouldOpenSlashMenu({
        editable: true,
        selectionEmpty: true,
        inCodeBlock: true,
        hasLinkMark: false,
        textBeforeCursorInBlock: "",
      }),
    ).toBe(false);

    expect(
      shouldOpenSlashMenu({
        editable: true,
        selectionEmpty: true,
        inCodeBlock: false,
        hasLinkMark: true,
        textBeforeCursorInBlock: " ",
      }),
    ).toBe(false);

    expect(sanitizeLinkHref("https://example.com/docs")).toBe("https://example.com/docs");
    expect(sanitizeLinkHref("javascript:alert(1)")).toBe("");
    expect(sanitizeImageSrc("/api/v1/projects/p1/files/f1/preview")).toBe(
      "/api/v1/projects/p1/files/f1/preview",
    );
  });
});
