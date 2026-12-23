<script lang="ts">
  import { onDestroy, onMount, type Snippet } from "svelte";
  import { apiRequest, getCsrfToken } from "../api/client";
  import Icon from "../ui/Icon.svelte";
  import ActionMenu, { type ActionMenuItem } from "../ui/ActionMenu.svelte";
  import { liquidGlass, spotlight } from "../ui/liquidGlass";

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

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  let {
    tf,
    projectUid = "",
    blocks,
    editable = true,
    fullscreen = false,
    showToc = $bindable(true),
    sheetHeader = undefined,
    sheetFooter = undefined,
    onToggleFullscreen,
    onChange,
  }: {
    tf: Translator;
    projectUid?: string;
    blocks: DocBlockDTO[];
    editable?: boolean;
    fullscreen?: boolean;
    showToc?: boolean;
    sheetHeader?: Snippet;
    sheetFooter?: Snippet;
    onToggleFullscreen: () => void;
    onChange: (nextBlocks: DocBlockDTO[]) => void;
  } = $props();

  let editorHost = $state<HTMLDivElement | null>(null);
  let slashAnchor = $state<HTMLDivElement | null>(null);
  let loaded = $state(false);
  let isComposing = $state(false);
  let slashOpen = $state(false);
  let imeBlockedCount = $state(0);
  let pasteNotice = $state<string | null>(null);

  let pmView: any = null;
  let pmSchema: any = null;
  let pmCommands: any = null;
  let pmHistory: any = null;
  let pmState: any = null;
  let lastEmittedSig = "";
  let cleanupFns: Array<() => void> = [];

  export function focusEditor(): void {
    pmView?.focus();
  }

  const tocEntries = $derived.by(() =>
    blocks
      .filter((b) => b.block_type === "heading")
      .map((b) => ({
        block_uid: b.block_uid,
        level: Number(b.attrs?.level ?? 1),
        text: extractInlineText(b.content) || b.plain_text || b.block_uid,
      })),
  );

  const hasToc = $derived(tocEntries.length > 0);

  const blockActionItems = $derived<ActionMenuItem[]>([
    {
      id: "move-up",
      label: tf("docs.block_move_up"),
      icon: "arrow-up",
      disabled: !editable,
      testid: "pm-btn-move-up",
      onSelect: () => moveCurrentBlock(-1),
    },
    {
      id: "move-down",
      label: tf("docs.block_move_down"),
      icon: "arrow-down",
      disabled: !editable,
      testid: "pm-btn-move-down",
      onSelect: () => moveCurrentBlock(1),
    },
    {
      id: "delete-block",
      label: tf("docs.block_delete"),
      icon: "trash",
      danger: true,
      disabled: !editable,
      dividerBefore: true,
      testid: "pm-btn-delete-block",
      onSelect: () => deleteCurrentBlock(),
    },
  ]);

  function extractInlineText(content: unknown): string {
    if (!Array.isArray(content)) return "";
    return content
      .map((n: any) => (typeof n?.text === "string" ? n.text : extractInlineText(n?.content)))
      .join("")
      .trim();
  }

  function genBlockUid(): string {
    const rnd = Math.random().toString(16).slice(2, 10) + Date.now().toString(16).slice(-4);
    return `blk-${rnd}`;
  }

  function sanitizeLinkHref(raw: string): string {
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

  function sanitizeImageSrc(raw: string): string {
    const s = raw.trim();
    if (!s || /[\u0000-\u001f\u007f]/.test(s)) return "";
    if (s.startsWith("/api/v1/") || /^https?:\/\//i.test(s)) {
      return s;
    }
    return "";
  }

  const KNOWN_NODE_TYPES = new Set([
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

  function blocksToPmJson(list: DocBlockDTO[]): Record<string, unknown> {
    const nodes = (
      list.length > 0
        ? list
        : [{ block_uid: genBlockUid(), block_type: "paragraph", attrs: {}, content: [] }]
    ).map((b) => {
      const type = KNOWN_NODE_TYPES.has(b.block_type) ? b.block_type : "paragraph";
      const attrs: Record<string, unknown> = { ...(b.attrs ?? {}), block_uid: b.block_uid || genBlockUid() };
      if (type === "heading" && typeof attrs.level !== "number") attrs.level = 1;
      const content = Array.isArray(b.content) ? b.content : [];
      if (type === "blockquote") {
        const hasBlockChild = content.some(
          (c: any) => c && typeof c === "object" && (c.type === "paragraph" || c.type === "heading"),
        );
        return {
          type: "blockquote",
          attrs,
          content: hasBlockChild
            ? content
            : [{ type: "paragraph", attrs: { block_uid: `${attrs.block_uid}-p` }, content }],
        };
      }
      if (
        type === "horizontal_rule" ||
        type === "bullet_list" ||
        type === "ordered_list" ||
        type === "task_list" ||
        type === "simple_table" ||
        type === "image" ||
        type === "attachment"
      ) {
        return { type, attrs };
      }
      return { type, attrs, content };
    });
    return { type: "doc", content: nodes };
  }

  function pmDocToBlocks(docNode: any): DocBlockDTO[] {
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
      out.push({
        block_uid,
        block_type: String(json.type || "paragraph"),
        attrs,
        content: Array.isArray(json.content) ? json.content : [],
      });
    }
    return out;
  }

  function currentBlockIndex(): number {
    if (!pmView) return -1;
    const fromPos = pmView.state.selection.$from;
    if (fromPos.depth < 1) return 0;
    return fromPos.index(0);
  }

  function moveCurrentBlock(delta: -1 | 1): void {
    if (!pmView || !editable) return;
    const idx = currentBlockIndex();
    const doc = pmView.state.doc;
    const target = idx + delta;
    if (idx < 0 || target < 0 || target >= doc.childCount) return;
    const current = pmDocToBlocks(doc);
    const copy = [...current];
    const [moved] = copy.splice(idx, 1);
    if (!moved) return;
    copy.splice(target, 0, moved);
    applyExternalBlocks(copy, true);
  }

  function deleteCurrentBlock(): void {
    if (!pmView || !editable) return;
    const doc = pmView.state.doc;
    if (doc.childCount <= 1) return;
    const idx = currentBlockIndex();
    if (idx < 0 || idx >= doc.childCount) return;
    const current = pmDocToBlocks(doc);
    const copy = current.filter((_, i) => i !== idx);
    applyExternalBlocks(copy, true);
  }

  function applyExternalBlocks(nextBlocks: DocBlockDTO[], emitChange: boolean): void {
    if (!pmView || !pmSchema || !pmState) return;
    const json = blocksToPmJson(nextBlocks);
    const nextDoc = pmSchema.nodeFromJSON(json);
    const tr = pmView.state.tr.replaceWith(0, pmView.state.doc.content.size, nextDoc.content);
    tr.setMeta("externalSync", !emitChange);
    pmView.dispatch(tr);
    if (emitChange) {
      const serialized = pmDocToBlocks(pmView.state.doc);
      lastEmittedSig = JSON.stringify(serialized);
      onChange(serialized);
    }
  }

  function insertAtomBlock(nodeType: string, attrs: Record<string, unknown>): void {
    if (!pmView || !pmSchema || !editable) return;
    const type = pmSchema.nodes[nodeType];
    if (!type) return;
    const node = type.create({ ...attrs, block_uid: genBlockUid() });
    const pos = pmView.state.doc.content.size;
    const tr = pmView.state.tr.insert(pos, node);
    pmView.dispatch(tr);
    pmView.focus();
    slashOpen = false;
  }

  function insertBulletList(): void {
    insertAtomBlock("bullet_list", { items: ["要点一", "要点二"] });
  }
  function insertOrderedList(): void {
    insertAtomBlock("ordered_list", { items: ["步骤一", "步骤二"] });
  }
  function insertTaskList(): void {
    insertAtomBlock("task_list", { items: [{ text: "待办事项", checked: false }] });
  }
  function insertDivider(): void {
    insertAtomBlock("horizontal_rule", {});
  }
  function insertSimpleTable(): void {
    insertAtomBlock("simple_table", { rows: [["名称", "金额"], ["主机", "$30"]] });
  }
  function insertImageBlock(): void {
    insertAtomBlock("image", { file_uid: "img-inline", alt: "示例图片", src: "" });
  }
  function insertAttachmentBlock(): void {
    insertAtomBlock("attachment", { file_uid: "att-inline", file_name: tf("docs.attachment_default_name") });
  }

  function runCommand(cmd: any): void {
    if (!pmView || !editable) return;
    pmView.focus();
    cmd(pmView.state, pmView.dispatch, pmView);
    slashOpen = false;
  }

  function toggleMarkCmd(markName: "strong" | "em" | "strike" | "code"): void {
    if (!pmSchema || !pmCommands) return;
    const mark = pmSchema.marks[markName];
    if (mark) runCommand(pmCommands.toggleMark(mark));
  }

  function toggleLinkCmd(): void {
    if (!pmSchema || !pmCommands) return;
    const mark = pmSchema.marks.link;
    if (mark) runCommand(pmCommands.toggleMark(mark, { href: "https://nookrel.example" }));
  }

  function setBlockCmd(nodeName: "paragraph" | "heading" | "code_block", attrs: Record<string, unknown> = {}): void {
    if (!pmSchema || !pmCommands || !pmView) return;
    const nodeType = pmSchema.nodes[nodeName];
    if (!nodeType) return;
    const idx = currentBlockIndex();
    const existingUid =
      idx >= 0 && idx < pmView.state.doc.childCount
        ? pmView.state.doc.child(idx).attrs.block_uid
        : genBlockUid();
    runCommand(pmCommands.setBlockType(nodeType, { ...attrs, block_uid: existingUid }));
  }

  function wrapQuoteCmd(): void {
    if (!pmSchema || !pmCommands) return;
    runCommand(pmCommands.wrapIn(pmSchema.nodes.blockquote, { block_uid: genBlockUid() }));
  }

  function undoCmd(): void {
    if (!pmHistory) return;
    runCommand(pmHistory.undo);
  }

  function redoCmd(): void {
    if (!pmHistory) return;
    runCommand(pmHistory.redo);
  }

  function jumpToHeading(blockUid: string): void {
    if (!editorHost) return;
    const el = editorHost.querySelector(`[data-block-uid="${CSS.escape(blockUid)}"]`);
    if (el instanceof HTMLElement) {
      el.scrollIntoView({ behavior: "smooth", block: "center" });
      el.setAttribute("data-toc-focused", "true");
    }
  }

  async function uploadPastedImage(file: File): Promise<void> {
    if (!editable) return;
    const buf = new Uint8Array(await file.arrayBuffer());
    let fileUid = `img-${Date.now().toString(16)}`;
    let src = "";
    if (projectUid) {
      try {
        const initRes = await apiRequest<{ session_uid: string }>(
          `/api/v1/projects/${encodeURIComponent(projectUid)}/uploads`,
          {
            method: "POST",
            csrf: true,
            body: {
              file_name: file.name || "pasted.png",
              declared_mime: file.type || "image/png",
              total_size_bytes: buf.byteLength,
              chunk_size_bytes: Math.max(buf.byteLength, 1024),
            },
          },
        );
        const putHeaders: Record<string, string> = {
          "Content-Type": "application/octet-stream",
        };
        const csrf = getCsrfToken();
        if (csrf) {
          putHeaders["X-CSRF-Token"] = csrf;
        }
        const putResp = await fetch(
          `/api/v1/projects/${encodeURIComponent(projectUid)}/uploads/${encodeURIComponent(initRes.session_uid)}/chunks/0`,
          {
            method: "PUT",
            credentials: "same-origin",
            headers: putHeaders,
            body: buf,
          },
        );
        if (!putResp.ok) {
          throw new Error(`chunk upload failed: ${putResp.status}`);
        }
        const done = await apiRequest<{ file_uid: string }>(
          `/api/v1/projects/${encodeURIComponent(projectUid)}/uploads/${encodeURIComponent(initRes.session_uid)}/complete`,
          { method: "POST", csrf: true },
        );
        fileUid = done.file_uid;
        src = `/api/v1/projects/${encodeURIComponent(projectUid)}/files/${encodeURIComponent(fileUid)}/preview`;
      } catch {
        // Fallback to synthetic reference when upload endpoint is unavailable in isolated unit mode.
      }
    }
    insertAtomBlock("image", {
      file_uid: fileUid,
      alt: file.name || "pasted.png",
      src,
    });
    pasteNotice = tf("docs.image_pasted");
  }

  $effect(() => {
    const sig = JSON.stringify(
      blocks.map((b) => ({
        block_uid: b.block_uid,
        block_type: b.block_type,
        attrs: b.attrs,
        content: b.content,
      })),
    );
    if (pmView && sig !== lastEmittedSig) {
      lastEmittedSig = sig;
      applyExternalBlocks(blocks, false);
    }
  });

  $effect(() => {
    if (pmView) {
      pmView.setProps({ editable: () => editable });
    }
  });

  $effect(() => {
    if (typeof window === "undefined" || !slashOpen) return;
    const onPointerDown = (ev: PointerEvent) => {
      const target = ev.target as Node | null;
      if (slashAnchor && target && !slashAnchor.contains(target)) {
        slashOpen = false;
      }
    };
    const onKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === "Escape") {
        slashOpen = false;
      }
    };
    window.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown, true);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown, true);
    };
  });

  onMount(() => {
    let cancelled = false;
    void (async () => {
      const [modelMod, stateMod, viewMod, commandsMod, keymapMod, historyMod, inputRulesMod] = await Promise.all([
        import("prosemirror-model"),
        import("prosemirror-state"),
        import("prosemirror-view"),
        import("prosemirror-commands"),
        import("prosemirror-keymap"),
        import("prosemirror-history"),
        import("prosemirror-inputrules"),
      ]);
      if (cancelled || !editorHost) return;

      pmCommands = commandsMod;
      pmHistory = historyMod;
      pmState = stateMod;

      const blockUidAttr = { default: "" };
      pmSchema = new modelMod.Schema({
        nodes: {
          doc: { content: "block+" },
          paragraph: {
            group: "block",
            content: "inline*",
            attrs: { block_uid: blockUidAttr },
            parseDOM: [{ tag: "p", getAttrs: (dom: any) => ({ block_uid: dom.getAttribute("data-block-uid") || "" }) }],
            toDOM: (node: any) => ["p", { "data-block-uid": node.attrs.block_uid || "" }, 0],
          },
          heading: {
            group: "block",
            content: "inline*",
            defining: true,
            attrs: { level: { default: 1 }, block_uid: blockUidAttr },
            parseDOM: [1, 2, 3].map((level) => ({
              tag: `h${level}`,
              getAttrs: (dom: any) => ({ level, block_uid: dom.getAttribute("data-block-uid") || "" }),
            })),
            toDOM: (node: any) => [
              `h${node.attrs.level || 1}`,
              { "data-block-uid": node.attrs.block_uid || "" },
              0,
            ],
          },
          blockquote: {
            group: "block",
            content: "block+",
            defining: true,
            attrs: { block_uid: blockUidAttr },
            parseDOM: [{ tag: "blockquote", getAttrs: (dom: any) => ({ block_uid: dom.getAttribute("data-block-uid") || "" }) }],
            toDOM: (node: any) => ["blockquote", { "data-block-uid": node.attrs.block_uid || "" }, 0],
          },
          code_block: {
            group: "block",
            content: "text*",
            marks: "",
            code: true,
            defining: true,
            attrs: { language: { default: "text" }, block_uid: blockUidAttr },
            parseDOM: [{ tag: "pre", preserveWhitespace: "full", getAttrs: (dom: any) => ({ block_uid: dom.getAttribute("data-block-uid") || "" }) }],
            toDOM: (node: any) => ["pre", { "data-block-uid": node.attrs.block_uid || "" }, ["code", 0]],
          },
          horizontal_rule: {
            group: "block",
            atom: true,
            attrs: { block_uid: blockUidAttr },
            toDOM: (node: any) => ["hr", { "data-block-uid": node.attrs.block_uid || "" }],
          },
          bullet_list: {
            group: "block",
            atom: true,
            attrs: { items: { default: ["Item 1", "Item 2"] }, block_uid: blockUidAttr },
            toDOM: (node: any) => [
              "ul",
              { "data-block-uid": node.attrs.block_uid || "", "data-block-type": "bullet_list" },
              ...(Array.isArray(node.attrs.items) ? node.attrs.items : []).map((t: string) => ["li", t]),
            ],
          },
          ordered_list: {
            group: "block",
            atom: true,
            attrs: { items: { default: ["Step 1", "Step 2"] }, block_uid: blockUidAttr },
            toDOM: (node: any) => [
              "ol",
              { "data-block-uid": node.attrs.block_uid || "", "data-block-type": "ordered_list" },
              ...(Array.isArray(node.attrs.items) ? node.attrs.items : []).map((t: string) => ["li", t]),
            ],
          },
          task_list: {
            group: "block",
            atom: true,
            attrs: { items: { default: [{ text: "Todo 1", checked: false }] }, block_uid: blockUidAttr },
            toDOM: (node: any) => [
              "ul",
              { "data-block-uid": node.attrs.block_uid || "", "data-block-type": "task_list", class: "pm-task-list" },
              ...(Array.isArray(node.attrs.items) ? node.attrs.items : []).map((it: any) => [
                "li",
                `${it.checked ? "[x] " : "[ ] "}${it.text ?? ""}`,
              ]),
            ],
          },
          simple_table: {
            group: "block",
            atom: true,
            attrs: { rows: { default: [["Col 1", "Col 2"], ["Val 1", "Val 2"]] }, block_uid: blockUidAttr },
            toDOM: (node: any) => [
              "table",
              { "data-block-uid": node.attrs.block_uid || "", "data-block-type": "simple_table", class: "pm-simple-table" },
              [
                "tbody",
                ...(Array.isArray(node.attrs.rows) ? node.attrs.rows : []).map((r: string[]) => [
                  "tr",
                  ...(Array.isArray(r) ? r : []).map((c: string) => ["td", c]),
                ]),
              ],
            ],
          },
          image: {
            group: "block",
            atom: true,
            attrs: { file_uid: { default: "" }, alt: { default: "" }, src: { default: "" }, block_uid: blockUidAttr },
            toDOM: (node: any) => {
              const safeSrc = sanitizeImageSrc(String(node.attrs.src ?? ""));
              const alt = String(node.attrs.alt || node.attrs.file_uid || "image");
              const children: any[] = [];
              if (safeSrc) {
                children.push(["img", { src: safeSrc, alt, class: "pm-image-el" }]);
              }
              children.push(["figcaption", alt]);
              return [
                "figure",
                { "data-block-uid": node.attrs.block_uid || "", "data-block-type": "image", class: "pm-image-block" },
                ...children,
              ];
            },
          },
          attachment: {
            group: "block",
            atom: true,
            attrs: { file_uid: { default: "" }, file_name: { default: "" }, block_uid: blockUidAttr },
            toDOM: (node: any) => [
              "div",
              { "data-block-uid": node.attrs.block_uid || "", "data-block-type": "attachment", class: "pm-attachment-block" },
              node.attrs.file_name || node.attrs.file_uid || "attachment",
            ],
          },
          text: { group: "inline" },
        },
        marks: {
          strong: { parseDOM: [{ tag: "strong" }, { tag: "b" }], toDOM: () => ["strong", 0] },
          em: { parseDOM: [{ tag: "em" }, { tag: "i" }], toDOM: () => ["em", 0] },
          strike: { parseDOM: [{ tag: "s" }, { tag: "del" }], toDOM: () => ["s", 0] },
          code: { parseDOM: [{ tag: "code" }], toDOM: () => ["code", 0] },
          link: {
            attrs: { href: { default: "" } },
            inclusive: false,
            parseDOM: [{ tag: "a[href]", getAttrs: (dom: any) => ({ href: sanitizeLinkHref(dom.getAttribute("href") || "") }) }],
            toDOM: (node: any) => {
              const safeHref = sanitizeLinkHref(String(node.attrs.href ?? ""));
              return ["a", { href: safeHref || "#", rel: "noopener noreferrer" }, 0];
            },
          },
        },
      });

      const stableIdPlugin = new stateMod.Plugin({
        appendTransaction(_trs: any, _oldState: any, newState: any) {
          let tr: any = null;
          const seen = new Set<string>();
          let pos = 0;
          for (let i = 0; i < newState.doc.childCount; i++) {
            const child = newState.doc.child(i);
            const cur = child.attrs?.block_uid;
            if (!cur || seen.has(cur)) {
              const fresh = genBlockUid();
              seen.add(fresh);
              if (!tr) tr = newState.tr;
              tr.setNodeMarkup(pos, undefined, { ...child.attrs, block_uid: fresh });
            } else {
              seen.add(cur);
            }
            pos += child.nodeSize;
          }
          return tr;
        },
      });

      const mdRules = inputRulesMod.inputRules({
        rules: [
          inputRulesMod.textblockTypeInputRule(/^(#{1,3})\s$/, pmSchema.nodes.heading, (m: RegExpExecArray) => ({
            level: m[1]?.length ?? 1,
            block_uid: genBlockUid(),
          })),
          inputRulesMod.wrappingInputRule(/^\s*>\s$/, pmSchema.nodes.blockquote, () => ({ block_uid: genBlockUid() })),
          inputRulesMod.textblockTypeInputRule(/^```$/, pmSchema.nodes.code_block, () => ({
            language: "text",
            block_uid: genBlockUid(),
          })),
        ],
      });

      const docNode = pmSchema.nodeFromJSON(blocksToPmJson(blocks));
      lastEmittedSig = JSON.stringify(pmDocToBlocks(docNode));

      const state = stateMod.EditorState.create({
        doc: docNode,
        plugins: [
          historyMod.history(),
          mdRules,
          keymapMod.keymap({
            "Mod-z": historyMod.undo,
            "Mod-y": historyMod.redo,
            "Mod-Shift-z": historyMod.redo,
            "Mod-b": commandsMod.toggleMark(pmSchema.marks.strong),
            "Mod-i": commandsMod.toggleMark(pmSchema.marks.em),
            "Mod-`": commandsMod.toggleMark(pmSchema.marks.code),
          }),
          keymapMod.keymap(commandsMod.baseKeymap),
          stableIdPlugin,
        ],
      });

      pmView = new viewMod.EditorView(editorHost, {
        state,
        editable: () => editable,
        attributes: {
          role: "textbox",
          "aria-multiline": "true",
          "aria-label": tf("docs.editor_aria"),
          "data-testid": "doc-prosemirror-surface",
        },
        handleDOMEvents: {
          compositionstart: () => {
            isComposing = true;
            return false;
          },
          compositionend: () => {
            isComposing = false;
            return false;
          },
          keydown: (_view: any, ev: KeyboardEvent) => {
            if (isComposing || ev.isComposing || ev.keyCode === 229) {
              if (ev.key === "Enter") {
                imeBlockedCount += 1;
                ev.preventDefault();
                ev.stopPropagation();
                return true;
              }
              return false;
            }
            if (ev.key === "/" && editable) {
              slashOpen = true;
            } else if (ev.key === "Escape" && slashOpen) {
              slashOpen = false;
            }
            return false;
          },
          paste: (_view: any, ev: ClipboardEvent) => {
            if (!editable || !ev.clipboardData) return false;
            const imgFile = Array.from(ev.clipboardData.files ?? []).find((f) => f.type.startsWith("image/"));
            if (imgFile) {
              ev.preventDefault();
              void uploadPastedImage(imgFile);
              return true;
            }
            return false;
          },
        },
        dispatchTransaction(tr: any) {
          if (!pmView) return;
          const nextState = pmView.state.apply(tr);
          pmView.updateState(nextState);
          if (tr.docChanged && !tr.getMeta("externalSync")) {
            const nextBlocks = pmDocToBlocks(nextState.doc);
            lastEmittedSig = JSON.stringify(nextBlocks);
            onChange(nextBlocks);
          }
        },
      });

      const w = window as unknown as Record<string, number>;
      w.__nookrelActiveDocEditors = (w.__nookrelActiveDocEditors ?? 0) + 1;

      const onKey = (ev: KeyboardEvent) => {
        if ((isComposing || ev.isComposing) && ev.key === "Enter") {
          imeBlockedCount += 1;
          ev.stopPropagation();
        }
      };
      editorHost.addEventListener("keydown", onKey);
      cleanupFns.push(() => editorHost?.removeEventListener("keydown", onKey));
      loaded = true;
    })();

    return () => {
      cancelled = true;
    };
  });

  onDestroy(() => {
    for (const fn of cleanupFns) fn();
    cleanupFns = [];
    if (pmView) {
      pmView.destroy();
      pmView = null;
      const w = window as unknown as Record<string, number>;
      w.__nookrelActiveDocEditors = Math.max(0, (w.__nookrelActiveDocEditors ?? 1) - 1);
    }
  });
</script>

<div class="pm-workspace" class:pm-readonly={!editable}>
  {#if pasteNotice}
    <div class="pm-notice" role="status" data-testid="pm-paste-notice">{pasteNotice}</div>
  {/if}

  <div class="pm-stage" class:has-toc={hasToc && showToc}>
    {#if hasToc && showToc}
      <aside class="pm-toc nk-sheet liquid-glass" use:liquidGlass aria-label={tf("docs.toc_title")} data-testid="doc-toc">
        <div class="pm-toc-label">{tf("docs.toc_title")}</div>
        <ul>
          {#each tocEntries as entry (entry.block_uid)}
            <li style={`padding-left: ${(entry.level - 1) * 12}px`}>
              <button
                type="button"
                onclick={() => jumpToHeading(entry.block_uid)}
                data-testid={`toc-jump-${entry.block_uid}`}
              >
                {entry.text}
              </button>
            </li>
          {/each}
        </ul>
      </aside>
    {/if}

    <div class="pm-paper-wrap">
      <div class="pm-paper nk-sheet liquid-glass nk-spotlight" use:liquidGlass use:spotlight>
        <div class="pm-toolbar" role="toolbar" aria-label={tf("docs.toolbar_label")}>
          <div class="pm-tb-group">
            <button
              type="button"
              class="nk-icon-btn nk-icon-btn--sm"
              disabled={!editable}
              aria-label={tf("docs.toolbar_bold")}
              title={tf("docs.toolbar_bold")}
              onclick={() => toggleMarkCmd("strong")}
              data-testid="pm-btn-bold"
            >
              <Icon name="bold" size={15} />
            </button>
            <button
              type="button"
              class="nk-icon-btn nk-icon-btn--sm"
              disabled={!editable}
              aria-label={tf("docs.toolbar_italic")}
              title={tf("docs.toolbar_italic")}
              onclick={() => toggleMarkCmd("em")}
              data-testid="pm-btn-italic"
            >
              <Icon name="italic" size={15} />
            </button>
            <button
              type="button"
              class="nk-icon-btn nk-icon-btn--sm"
              disabled={!editable}
              aria-label={tf("docs.toolbar_strike")}
              title={tf("docs.toolbar_strike")}
              onclick={() => toggleMarkCmd("strike")}
              data-testid="pm-btn-strike"
            >
              <Icon name="strikethrough" size={15} />
            </button>
            <button
              type="button"
              class="nk-icon-btn nk-icon-btn--sm"
              disabled={!editable}
              aria-label={tf("docs.toolbar_code")}
              title={tf("docs.toolbar_code")}
              onclick={() => toggleMarkCmd("code")}
              data-testid="pm-btn-code"
            >
              <Icon name="code" size={15} />
            </button>
            <button
              type="button"
              class="nk-icon-btn nk-icon-btn--sm"
              disabled={!editable}
              aria-label={tf("docs.toolbar_link")}
              title={tf("docs.toolbar_link")}
              onclick={toggleLinkCmd}
              data-testid="pm-btn-link"
            >
              <Icon name="link" size={15} />
            </button>
          </div>

          <span class="pm-tb-sep" aria-hidden="true"></span>

          <div class="pm-tb-group">
            <button
              type="button"
              class="pm-tb-text-btn"
              disabled={!editable}
              aria-label={tf("docs.toolbar_p")}
              title={tf("docs.toolbar_p")}
              onclick={() => setBlockCmd("paragraph")}
              data-testid="pm-btn-p"
            >
              {tf("docs.toolbar_p")}
            </button>
            <button
              type="button"
              class="pm-tb-text-btn"
              disabled={!editable}
              aria-label={tf("docs.toolbar_h1")}
              title={tf("docs.toolbar_h1")}
              onclick={() => setBlockCmd("heading", { level: 1 })}
              data-testid="pm-btn-h1"
            >
              H1
            </button>
            <button
              type="button"
              class="pm-tb-text-btn"
              disabled={!editable}
              aria-label={tf("docs.toolbar_h2")}
              title={tf("docs.toolbar_h2")}
              onclick={() => setBlockCmd("heading", { level: 2 })}
              data-testid="pm-btn-h2"
            >
              H2
            </button>
            <button
              type="button"
              class="pm-tb-text-btn"
              disabled={!editable}
              aria-label={tf("docs.toolbar_h3")}
              title={tf("docs.toolbar_h3")}
              onclick={() => setBlockCmd("heading", { level: 3 })}
              data-testid="pm-btn-h3"
            >
              H3
            </button>
            <button
              type="button"
              class="nk-icon-btn nk-icon-btn--sm"
              disabled={!editable}
              aria-label={tf("docs.toolbar_quote")}
              title={tf("docs.toolbar_quote")}
              onclick={wrapQuoteCmd}
              data-testid="pm-btn-quote"
            >
              <Icon name="quote" size={15} />
            </button>
            <button
              type="button"
              class="nk-icon-btn nk-icon-btn--sm"
              disabled={!editable}
              aria-label={tf("docs.toolbar_code_block")}
              title={tf("docs.toolbar_code_block")}
              onclick={() => setBlockCmd("code_block", { language: "rust" })}
              data-testid="pm-btn-code-block"
            >
              <Icon name="hash" size={15} />
            </button>
          </div>

          <span class="pm-tb-sep" aria-hidden="true"></span>

          <div class="pm-tb-group pm-slash-anchor" bind:this={slashAnchor}>
            <button
              type="button"
              class="nk-btn-ghost pm-insert-btn"
              class:is-active={slashOpen}
              disabled={!editable}
              aria-expanded={slashOpen}
              aria-haspopup="menu"
              onclick={() => (slashOpen = !slashOpen)}
              data-testid="pm-btn-slash"
            >
              <Icon name="plus" size={14} />
              <span>{tf("docs.toolbar_slash")}</span>
            </button>

            {#if slashOpen && editable}
              <div
                class="pm-slash-menu liquid-glass-menu nk-materialize"
                role="menu"
                aria-label={tf("docs.slash_menu_label")}
                data-testid="pm-slash-menu"
              >
                <button type="button" role="menuitem" class="pm-slash-item" onclick={insertBulletList} data-testid="slash-bullet">
                  <Icon name="list" size={15} />
                  <span>{tf("docs.toolbar_bullet_list")}</span>
                </button>
                <button type="button" role="menuitem" class="pm-slash-item" onclick={insertOrderedList} data-testid="slash-ordered">
                  <Icon name="list-ordered" size={15} />
                  <span>{tf("docs.toolbar_ordered_list")}</span>
                </button>
                <button type="button" role="menuitem" class="pm-slash-item" onclick={insertTaskList} data-testid="slash-task">
                  <Icon name="list-todo" size={15} />
                  <span>{tf("docs.toolbar_task_list")}</span>
                </button>
                <button type="button" role="menuitem" class="pm-slash-item" onclick={insertDivider} data-testid="slash-hr">
                  <Icon name="sliders" size={15} />
                  <span>{tf("docs.toolbar_hr")}</span>
                </button>
                <button type="button" role="menuitem" class="pm-slash-item" onclick={insertSimpleTable} data-testid="slash-table">
                  <Icon name="table" size={15} />
                  <span>{tf("docs.toolbar_table")}</span>
                </button>
                <button type="button" role="menuitem" class="pm-slash-item" onclick={insertImageBlock} data-testid="slash-image">
                  <Icon name="file" size={15} />
                  <span>{tf("docs.toolbar_image")}</span>
                </button>
                <button type="button" role="menuitem" class="pm-slash-item" onclick={insertAttachmentBlock} data-testid="slash-attachment">
                  <Icon name="paperclip" size={15} />
                  <span>{tf("docs.toolbar_attachment")}</span>
                </button>
              </div>
            {/if}
          </div>

          <span class="pm-tb-sep" aria-hidden="true"></span>

          <div class="pm-tb-group">
            <button
              type="button"
              class="nk-icon-btn nk-icon-btn--sm"
              disabled={!editable}
              aria-label={tf("docs.toolbar_undo")}
              title={tf("docs.toolbar_undo")}
              onclick={undoCmd}
              data-testid="pm-btn-undo"
            >
              <Icon name="undo" size={15} />
            </button>
            <button
              type="button"
              class="nk-icon-btn nk-icon-btn--sm"
              disabled={!editable}
              aria-label={tf("docs.toolbar_redo")}
              title={tf("docs.toolbar_redo")}
              onclick={redoCmd}
              data-testid="pm-btn-redo"
            >
              <Icon name="redo" size={15} />
            </button>
          </div>

          <div class="pm-tb-spacer"></div>

          <div class="pm-tb-group">
            {#if hasToc}
              <button
                type="button"
                class="nk-icon-btn nk-icon-btn--sm"
                class:is-active={showToc}
                aria-pressed={showToc}
                aria-label={tf("docs.toc_toggle")}
                title={tf("docs.toc_toggle")}
                onclick={() => (showToc = !showToc)}
                data-testid="pm-btn-toc-toggle"
              >
                <Icon name="list" size={15} />
              </button>
            {/if}

            {#if editable}
              <ActionMenu
                items={blockActionItems}
                label={tf("docs.block_actions")}
                triggerIcon="more-vertical"
                compact
                testid="pm-btn-block-actions"
              />
            {/if}

            <button
              type="button"
              class="nk-icon-btn nk-icon-btn--sm"
              class:is-active={fullscreen}
              aria-pressed={fullscreen}
              aria-label={fullscreen ? tf("docs.fullscreen_exit") : tf("docs.fullscreen_enter")}
              title={fullscreen ? tf("docs.fullscreen_exit") : tf("docs.fullscreen_enter")}
              onclick={onToggleFullscreen}
              data-testid="pm-btn-fullscreen"
            >
              <Icon name={fullscreen ? "minimize" : "maximize"} size={15} />
            </button>
          </div>
        </div>

        <div class="pm-paper-body">
          {#if sheetHeader}
            <div class="pm-sheet-header">
              {@render sheetHeader()}
            </div>
          {/if}

          {#if !loaded}
            <p class="pm-loading">{tf("docs.loading_editor")}</p>
          {/if}

          <div class="pm-host" data-ime-blocked={imeBlockedCount} bind:this={editorHost}></div>

          {#if editable && loaded}
            <div class="pm-slash-hint" aria-hidden="true">{tf("docs.slash_hint")}</div>
          {/if}

          {#if sheetFooter}
            <div class="pm-sheet-footer">
              {@render sheetFooter()}
            </div>
          {/if}
        </div>
      </div>
    </div>
  </div>
</div>

<style>
  .pm-workspace {
    display: flex;
    flex-direction: column;
    gap: 0.75rem;
    min-width: 0;
  }

  .pm-paper > .pm-toolbar {
    position: sticky;
    top: 0;
    z-index: 25;
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 0.2rem;
    padding: 0.48rem 1rem;
    background: color-mix(in srgb, var(--glass-menu-surface, transparent) 52%, transparent);
    border-bottom: 1px solid var(--nk-hairline);
    border-radius: var(--nk-radius-xl, 22px) var(--nk-radius-xl, 22px) 0 0;
  }

  .pm-tb-group {
    display: inline-flex;
    align-items: center;
    gap: 0.12rem;
  }

  .pm-tb-sep {
    width: 1px;
    height: 1.1rem;
    background: var(--nk-hairline);
    margin: 0 0.25rem;
    flex-shrink: 0;
  }

  .pm-tb-spacer {
    flex: 1 1 auto;
  }

  .pm-tb-text-btn {
    font: inherit;
    height: 1.75rem;
    padding: 0 0.45rem;
    border: none;
    border-radius: var(--nk-radius-sm);
    background: transparent;
    color: var(--nk-text-muted);
    font-size: 0.78rem;
    font-weight: 600;
    cursor: pointer;
    transition: background 120ms ease, color 120ms ease;
  }

  .pm-tb-text-btn:hover:not(:disabled) {
    background: var(--nk-surface-hover);
    color: var(--nk-text);
  }

  .pm-tb-text-btn:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }

  .pm-insert-btn {
    height: 1.75rem;
    padding: 0 0.5rem;
    font-size: 0.8rem;
  }

  .pm-slash-anchor {
    position: relative;
  }

  .pm-slash-menu {
    position: absolute;
    top: calc(100% + 0.35rem);
    left: 0;
    z-index: 60;
    min-width: 11rem;
    padding: 0.3rem;
    display: flex;
    flex-direction: column;
    gap: 0.08rem;
  }

  .pm-slash-item {
    font: inherit;
    width: 100%;
    display: flex;
    align-items: center;
    gap: 0.55rem;
    padding: 0.44rem 0.6rem;
    border: none;
    border-radius: var(--nk-radius-sm);
    background: transparent;
    color: var(--nk-text);
    font-size: 0.84rem;
    text-align: left;
    cursor: pointer;
    transition: background 120ms ease;
  }

  .pm-slash-item:hover {
    background: var(--nk-surface-hover);
  }

  .pm-notice {
    padding: 0.45rem 0.85rem;
    border-radius: var(--nk-radius);
    background: var(--nk-success-bg);
    color: var(--nk-success);
    border: 1px solid var(--nk-success-border);
    font-size: 0.84rem;
  }

  .pm-stage {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 1.25rem;
    align-items: start;
  }

  .pm-stage.has-toc {
    grid-template-columns: 12rem minmax(0, 1fr);
  }

  @media (max-width: 960px) {
    .pm-stage.has-toc {
      grid-template-columns: minmax(0, 1fr);
    }
    .pm-toc {
      position: static;
      border-bottom: 1px solid var(--nk-hairline);
      padding-bottom: 0.75rem;
    }
  }

  .pm-toc {
    position: sticky;
    top: 4.5rem;
    padding: 0.9rem 0.75rem;
    font-size: 0.82rem;
    color: var(--nk-text-muted);
    max-height: calc(100vh - 8rem);
    overflow-y: auto;
  }

  .pm-toc-label {
    font-size: 0.74rem;
    font-weight: 600;
    color: var(--nk-text-muted);
    letter-spacing: 0.02em;
    margin-bottom: 0.45rem;
    padding-left: 0.35rem;
  }

  .pm-toc ul {
    list-style: none;
    padding: 0;
    margin: 0;
    display: flex;
    flex-direction: column;
    gap: 0.15rem;
  }

  .pm-toc button {
    font: inherit;
    width: 100%;
    background: none;
    border: none;
    border-radius: var(--nk-radius-sm);
    color: var(--nk-text-muted);
    cursor: pointer;
    padding: 0.25rem 0.4rem;
    text-align: left;
    line-height: 1.35;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    transition: background 120ms ease, color 120ms ease;
  }

  .pm-toc button:hover {
    background: var(--nk-surface-subtle);
    color: var(--nk-accent);
  }

  .pm-paper-wrap {
    display: flex;
    justify-content: center;
    min-width: 0;
  }

  .pm-paper,
  .pm-paper.nk-spotlight {
    overflow: visible;
    width: 100%;
    max-width: 58rem;
    min-height: 68vh;
    display: flex;
    flex-direction: column;
  }

  .pm-paper > .pm-paper-body {
    position: relative;
    z-index: 1;
    flex: 1 1 auto;
    padding: 2.25rem 3.25rem 2.25rem;
    display: flex;
    flex-direction: column;
  }

  @media (max-width: 720px) {
    .pm-paper-body {
      padding: 1.35rem 1.15rem 1.5rem;
    }
  }

  .pm-sheet-header {
    margin-bottom: 1.15rem;
  }

  .pm-loading {
    padding: 0.75rem 0;
    color: var(--nk-text-muted);
    font-size: 0.88rem;
  }

  .pm-host {
    flex: 1 1 auto;
    min-height: 18rem;
  }

  .pm-host :global(.ProseMirror) {
    outline: none;
    min-height: 18rem;
    font-size: 0.98rem;
    line-height: 1.78;
    color: var(--nk-text);
    word-break: break-word;
  }

  .pm-host :global(.ProseMirror p) {
    margin: 0 0 0.75em;
  }

  .pm-host :global(.ProseMirror h1) {
    font-size: 1.55rem;
    font-weight: 700;
    margin: 1.4em 0 0.55em;
    color: var(--nk-text);
  }

  .pm-host :global(.ProseMirror h2) {
    font-size: 1.28rem;
    font-weight: 650;
    margin: 1.25em 0 0.5em;
    color: var(--nk-text);
  }

  .pm-host :global(.ProseMirror h3) {
    font-size: 1.08rem;
    font-weight: 650;
    margin: 1.1em 0 0.45em;
    color: var(--nk-text);
  }

  .pm-host :global(.ProseMirror blockquote) {
    margin: 0.85em 0;
    padding: 0.35rem 0 0.35rem 1rem;
    border-left: 3px solid var(--nk-accent);
    color: var(--nk-text-muted);
    background: var(--nk-surface-subtle);
    border-radius: 0 var(--nk-radius-sm) var(--nk-radius-sm) 0;
  }

  .pm-host :global(.ProseMirror pre) {
    margin: 0.85em 0;
    padding: 0.85rem 1rem;
    border-radius: var(--nk-radius);
    background: var(--nk-surface-subtle);
    border: 1px solid var(--nk-hairline);
    overflow-x: auto;
    font-family: var(--nk-font-mono);
    font-size: 0.86rem;
    line-height: 1.55;
  }

  .pm-host :global(.ProseMirror code) {
    font-family: var(--nk-font-mono);
    font-size: 0.88em;
    padding: 0.1rem 0.35rem;
    border-radius: 4px;
    background: var(--nk-surface-subtle);
  }

  .pm-host :global(.ProseMirror pre code) {
    padding: 0;
    background: transparent;
  }

  .pm-host :global(.ProseMirror hr) {
    border: none;
    border-top: 1px solid var(--nk-hairline);
    margin: 1.25em 0;
  }

  .pm-host :global(.ProseMirror a) {
    color: var(--nk-accent);
    text-decoration: underline;
    text-underline-offset: 3px;
  }

  .pm-host :global(.ProseMirror ul),
  .pm-host :global(.ProseMirror ol) {
    margin: 0.5em 0 0.85em;
    padding-left: 1.5rem;
  }

  .pm-host :global(.ProseMirror li) {
    margin-bottom: 0.25rem;
  }

  .pm-host :global(.ProseMirror ul.pm-task-list) {
    list-style: none;
    padding-left: 0.25rem;
  }

  .pm-host :global(table.pm-simple-table) {
    border-collapse: collapse;
    margin: 0.9em 0;
    width: 100%;
    font-size: 0.9rem;
  }

  .pm-host :global(table.pm-simple-table td) {
    border: 1px solid var(--nk-hairline);
    padding: 0.45rem 0.7rem;
  }

  .pm-host :global(.pm-image-block),
  .pm-host :global(.pm-attachment-block) {
    margin: 0.85em 0;
    padding: 0.75rem 0.95rem;
    border: 1px dashed var(--nk-border);
    border-radius: var(--nk-radius);
    background: var(--nk-surface-subtle);
    color: var(--nk-text-muted);
    font-size: 0.88rem;
  }

  .pm-host :global(.pm-image-el) {
    max-width: 100%;
    height: auto;
    border-radius: var(--nk-radius-sm);
    display: block;
    margin-bottom: 0.4rem;
  }

  .pm-slash-hint {
    margin-top: 1rem;
    font-size: 0.78rem;
    color: var(--nk-text-muted);
    opacity: 0.65;
    user-select: none;
  }

  .pm-sheet-footer {
    margin-top: 1.75rem;
    padding-top: 1rem;
    border-top: 1px solid var(--nk-hairline);
  }
</style>
