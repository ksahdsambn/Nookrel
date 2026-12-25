export interface DocBlockDTO {
  block_uid: string;
  block_type: string;
  attrs: Record<string, unknown>;
  content: unknown[];
  plain_text?: string;
  position?: number;
  content_hash?: string;
  created_version?: number;
  updated_version?: number;
}

export function genBlockUid(): string {
  const rnd = Math.random().toString(16).slice(2, 10) + Date.now().toString(16).slice(-4);
  return `blk-${rnd}`;
}

export function sanitizeLinkHref(raw: string): string {
  const s = raw.trim();
  if (!s || /[\u0000-\u001f\u007f]/.test(s)) return "";
  if (s.startsWith("#")) return s;
  if (s.startsWith("/") && !s.startsWith("//")) return s;
  const lower = s.toLowerCase();
  if (lower.startsWith("http:") || lower.startsWith("https:") || lower.startsWith("mailto:")) {
    return s;
  }
  return "";
}

export function sanitizeImageSrc(raw: string): string {
  const s = raw.trim();
  if (!s || /[\u0000-\u001f\u007f]/.test(s)) return "";
  if (s.startsWith("/api/v1/") || /^https?:\/\//i.test(s)) {
    return s;
  }
  return "";
}

export const KNOWN_NODE_TYPES = new Set([
  "paragraph",
  "heading",
  "blockquote",
  "code_block",
  "horizontal_rule",
  "bullet_list",
  "ordered_list",
  "task_list",
  "simple_table",
  "image",
  "attachment",
]);

function textToInlineNodes(raw: unknown): Array<{ type: "text"; text: string }> {
  const text = typeof raw === "string" ? raw : raw == null ? "" : String(raw);
  return text.length > 0 ? [{ type: "text", text }] : [];
}

/**
 * Converts backend `DocBlockDTO[]` into a ProseMirror document JSON tree where
 * `bullet_list`, `ordered_list`, `task_list`, and `simple_table` are editable
 * nested content nodes (`list_item`, `task_item`, `table_row` -> `table_cell`).
 */
export function blocksToPmJson(list: DocBlockDTO[]): Record<string, unknown> {
  const source =
    list.length > 0
      ? list
      : [{ block_uid: genBlockUid(), block_type: "paragraph", attrs: {}, content: [] }];

  const nodes = source.map((b) => {
    const type = KNOWN_NODE_TYPES.has(b.block_type) ? b.block_type : "paragraph";
    const blockUid = b.block_uid || genBlockUid();
    const rawAttrs: Record<string, unknown> = { ...(b.attrs ?? {}), block_uid: blockUid };
    const content = Array.isArray(b.content) ? b.content : [];

    if (type === "heading" && typeof rawAttrs.level !== "number") {
      rawAttrs.level = 1;
    }

    if (type === "blockquote") {
      const hasBlockChild = content.some(
        (c: any) =>
          c && typeof c === "object" && (c.type === "paragraph" || c.type === "heading"),
      );
      return {
        type: "blockquote",
        attrs: rawAttrs,
        content: hasBlockChild
          ? content
          : [{ type: "paragraph", attrs: { block_uid: `${blockUid}-p` }, content }],
      };
    }

    if (type === "bullet_list" || type === "ordered_list") {
      const hasNestedItems = content.some(
        (c: any) => c && typeof c === "object" && c.type === "list_item",
      );
      if (hasNestedItems) {
        return { type, attrs: { block_uid: blockUid }, content };
      }
      const rawItems = Array.isArray(rawAttrs.items) ? rawAttrs.items : [""];
      const itemNodes = (rawItems.length > 0 ? rawItems : [""]).map((it) => ({
        type: "list_item",
        content: textToInlineNodes(typeof it === "object" && it && "text" in it ? (it as any).text : it),
      }));
      return {
        type,
        attrs: { block_uid: blockUid },
        content: itemNodes,
      };
    }

    if (type === "task_list") {
      const hasNestedTasks = content.some(
        (c: any) => c && typeof c === "object" && c.type === "task_item",
      );
      if (hasNestedTasks) {
        return { type, attrs: { block_uid: blockUid }, content };
      }
      const rawItems = Array.isArray(rawAttrs.items) ? rawAttrs.items : [{ text: "", checked: false }];
      const taskNodes = (rawItems.length > 0 ? rawItems : [{ text: "", checked: false }]).map(
        (it: any) => {
          const checked = Boolean(it && typeof it === "object" && it.checked);
          const text = it && typeof it === "object" ? (it.text ?? "") : String(it ?? "");
          return {
            type: "task_item",
            attrs: { checked },
            content: textToInlineNodes(text),
          };
        },
      );
      return {
        type: "task_list",
        attrs: { block_uid: blockUid },
        content: taskNodes,
      };
    }

    if (type === "simple_table") {
      const hasNestedRows = content.some(
        (c: any) => c && typeof c === "object" && c.type === "table_row",
      );
      if (hasNestedRows) {
        return { type, attrs: { block_uid: blockUid }, content };
      }
      const rawRows = Array.isArray(rawAttrs.rows) ? (rawAttrs.rows as unknown[]) : [[""]];
      const normalizedRows = rawRows
        .map((r) => (Array.isArray(r) && r.length > 0 ? r : [""]))
        .filter((r) => r.length > 0);
      const colCount = Math.max(1, ...normalizedRows.map((r) => r.length));
      const rowNodes = (normalizedRows.length > 0 ? normalizedRows : [Array(colCount).fill("")]).map(
        (r) => {
          const padded = Array.from({ length: colCount }, (_, idx) => r[idx] ?? "");
          return {
            type: "table_row",
            content: padded.map((cell) => ({
              type: "table_cell",
              content: textToInlineNodes(cell),
            })),
          };
        },
      );
      return {
        type: "simple_table",
        attrs: { block_uid: blockUid },
        content: rowNodes,
      };
    }

    if (type === "horizontal_rule" || type === "image" || type === "attachment") {
      return { type, attrs: rawAttrs };
    }

    return { type, attrs: rawAttrs, content };
  });

  return { type: "doc", content: nodes };
}

/**
 * Serializes a ProseMirror document back into backend-compatible `DocBlockDTO[]`
 * (`bullet_list` / `ordered_list` -> `attrs.items: string[]`,
 * `task_list` -> `attrs.items: Array<{ text, checked }>`,
 * `simple_table` -> `attrs.rows: string[][]`, with `content: []`).
 */
export function pmDocToBlocks(docNode: any): DocBlockDTO[] {
  const out: DocBlockDTO[] = [];
  for (let i = 0; i < docNode.childCount; i++) {
    const child = docNode.child(i);
    const json = child.toJSON();
    const rawAttrs = (json.attrs ?? {}) as Record<string, unknown>;
    const block_uid =
      typeof rawAttrs.block_uid === "string" && rawAttrs.block_uid.trim()
        ? rawAttrs.block_uid
        : genBlockUid();
    const attrs: Record<string, unknown> = { ...rawAttrs };
    delete attrs.block_uid;

    const blockType = String(json.type || "paragraph");

    if (blockType === "bullet_list" || blockType === "ordered_list") {
      const items: string[] = [];
      for (let j = 0; j < child.childCount; j++) {
        items.push(String(child.child(j).textContent ?? ""));
      }
      out.push({
        block_uid,
        block_type: blockType,
        attrs: { ...attrs, items },
        content: [],
      });
      continue;
    }

    if (blockType === "task_list") {
      const items: Array<{ text: string; checked: boolean }> = [];
      for (let j = 0; j < child.childCount; j++) {
        const itemNode = child.child(j);
        items.push({
          text: String(itemNode.textContent ?? ""),
          checked: Boolean(itemNode.attrs?.checked),
        });
      }
      out.push({
        block_uid,
        block_type: "task_list",
        attrs: { ...attrs, items },
        content: [],
      });
      continue;
    }

    if (blockType === "simple_table") {
      const rows: string[][] = [];
      for (let r = 0; r < child.childCount; r++) {
        const rowNode = child.child(r);
        const cells: string[] = [];
        for (let c = 0; c < rowNode.childCount; c++) {
          cells.push(String(rowNode.child(c).textContent ?? ""));
        }
        rows.push(cells);
      }
      out.push({
        block_uid,
        block_type: "simple_table",
        attrs: { ...attrs, rows },
        content: [],
      });
      continue;
    }

    out.push({
      block_uid,
      block_type: blockType,
      attrs,
      content: Array.isArray(json.content) ? json.content : [],
    });
  }
  return out;
}

/**
 * Determines whether typing `/` should open the slash-command menu.
 * Opens ONLY at the start of an empty block/line or immediately after whitespace,
 * NEVER mid-word, inside a URL/path, inside a code_block, or inside a link!
 */
export function shouldOpenSlashMenu(params: {
  editable: boolean;
  selectionEmpty: boolean;
  inCodeBlock: boolean;
  hasLinkMark: boolean;
  textBeforeCursorInBlock: string;
}): boolean {
  if (
    !params.editable ||
    !params.selectionEmpty ||
    params.inCodeBlock ||
    params.hasLinkMark
  ) {
    return false;
  }
  const before = params.textBeforeCursorInBlock;
  if (before.length === 0) {
    return true;
  }
  return /\s$/.test(before);
}

/**
 * Computes the insertion range for a new block at the current cursor block position
 * (never hardcoded to `doc.content.size`!).
 * - If the current top-level block is an empty paragraph (or contains only a single `/` trigger),
 *   replaces that paragraph in place.
 * - Otherwise inserts immediately after the top-level block containing the cursor.
 */
export function resolveCursorBlockInsertion(
  state: any,
  slashTypedFrom?: number | null,
): { from: number; to: number; replacedCurrentBlock: boolean } {
  const { $from, $to } = state.selection;
  if ($from.depth < 1) {
    const pos = Math.min(state.selection.to, state.doc.content.size);
    return { from: pos, to: pos, replacedCurrentBlock: false };
  }
  const topNode = $from.node(1);
  const blockStart = $from.before(1);
  const blockEnd = $from.after(1);
  const blockText = String(topNode.textContent ?? "");

  if (
    topNode.type?.name === "paragraph" &&
    (topNode.content.size === 0 || (slashTypedFrom != null && blockText === "/"))
  ) {
    return { from: blockStart, to: blockEnd, replacedCurrentBlock: true };
  }

  const insertPos = $to.depth >= 1 ? $to.after(1) : state.selection.to;
  return { from: insertPos, to: insertPos, replacedCurrentBlock: false };
}
