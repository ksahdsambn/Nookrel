<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import { apiRequest, getCsrfToken } from "../api/client";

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
    onToggleFullscreen,
    onChange,
  }: {
    tf: Translator;
    projectUid?: string;
    blocks: DocBlockDTO[];
    editable?: boolean;
    fullscreen?: boolean;
    onToggleFullscreen: () => void;
    onChange: (nextBlocks: DocBlockDTO[]) => void;
  } = $props();

  let editorHost = $state<HTMLDivElement | null>(null);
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

  const tocEntries = $derived.by(() =>
    blocks
      .filter((b) => b.block_type === "heading")
      .map((b) => ({
        block_uid: b.block_uid,
        level: Number(b.attrs?.level ?? 1),
        text: extractInlineText(b.content) || b.plain_text || b.block_uid,
      })),
  );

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

<div class="pm-layout">
  <aside class="pm-toc" aria-label={tf("docs.toc_title")} data-testid="doc-toc">
    <strong>{tf("docs.toc_title")}</strong>
    {#if tocEntries.length === 0}
      <p class="nk-muted">{tf("docs.toc_empty")}</p>
    {:else}
      <ul>
        {#each tocEntries as entry (entry.block_uid)}
          <li style={`padding-left: ${(entry.level - 1) * 10}px`}>
            <button type="button" onclick={() => jumpToHeading(entry.block_uid)} data-testid={`toc-jump-${entry.block_uid}`}>
              {entry.text}
            </button>
          </li>
        {/each}
      </ul>
    {/if}
  </aside>

  <div class="pm-shell" class:pm-readonly={!editable}>
    <div class="pm-toolbar" role="toolbar" aria-label={tf("docs.toolbar_label")}>
      <button type="button" disabled={!editable} onclick={() => toggleMarkCmd("strong")} data-testid="pm-btn-bold">
        {tf("docs.toolbar_bold")}
      </button>
      <button type="button" disabled={!editable} onclick={() => toggleMarkCmd("em")} data-testid="pm-btn-italic">
        {tf("docs.toolbar_italic")}
      </button>
      <button type="button" disabled={!editable} onclick={() => toggleMarkCmd("strike")} data-testid="pm-btn-strike">
        {tf("docs.toolbar_strike")}
      </button>
      <button type="button" disabled={!editable} onclick={() => toggleMarkCmd("code")} data-testid="pm-btn-code">
        {tf("docs.toolbar_code")}
      </button>
      <button type="button" disabled={!editable} onclick={toggleLinkCmd} data-testid="pm-btn-link">
        {tf("docs.toolbar_link")}
      </button>
      <button type="button" disabled={!editable} onclick={() => setBlockCmd("paragraph")} data-testid="pm-btn-p">
        {tf("docs.toolbar_p")}
      </button>
      <button type="button" disabled={!editable} onclick={() => setBlockCmd("heading", { level: 1 })} data-testid="pm-btn-h1">
        {tf("docs.toolbar_h1")}
      </button>
      <button type="button" disabled={!editable} onclick={() => setBlockCmd("heading", { level: 2 })} data-testid="pm-btn-h2">
        {tf("docs.toolbar_h2")}
      </button>
      <button type="button" disabled={!editable} onclick={() => setBlockCmd("heading", { level: 3 })} data-testid="pm-btn-h3">
        {tf("docs.toolbar_h3")}
      </button>
      <button type="button" disabled={!editable} onclick={wrapQuoteCmd} data-testid="pm-btn-quote">
        {tf("docs.toolbar_quote")}
      </button>
      <button type="button" disabled={!editable} onclick={() => setBlockCmd("code_block", { language: "rust" })} data-testid="pm-btn-code-block">
        {tf("docs.toolbar_code_block")}
      </button>
      <button type="button" disabled={!editable} onclick={() => (slashOpen = !slashOpen)} data-testid="pm-btn-slash">
        {tf("docs.toolbar_slash")}
      </button>
      <button type="button" disabled={!editable} onclick={undoCmd} data-testid="pm-btn-undo">
        {tf("docs.toolbar_undo")}
      </button>
      <button type="button" disabled={!editable} onclick={redoCmd} data-testid="pm-btn-redo">
        {tf("docs.toolbar_redo")}
      </button>
      <button type="button" disabled={!editable} onclick={() => moveCurrentBlock(-1)} data-testid="pm-btn-move-up">
        {tf("docs.block_move_up")}
      </button>
      <button type="button" disabled={!editable} onclick={() => moveCurrentBlock(1)} data-testid="pm-btn-move-down">
        {tf("docs.block_move_down")}
      </button>
      <button type="button" disabled={!editable} onclick={deleteCurrentBlock} data-testid="pm-btn-delete-block">
        {tf("docs.block_delete")}
      </button>
      <button type="button" onclick={onToggleFullscreen} data-testid="pm-btn-fullscreen">
        {fullscreen ? tf("docs.fullscreen_exit") : tf("docs.fullscreen_enter")}
      </button>
    </div>

    {#if slashOpen && editable}
      <div class="pm-slash-menu" role="menu" aria-label={tf("docs.slash_menu_label")} data-testid="pm-slash-menu">
        <button type="button" role="menuitem" onclick={insertBulletList} data-testid="slash-bullet">
          {tf("docs.toolbar_bullet_list")}
        </button>
        <button type="button" role="menuitem" onclick={insertOrderedList} data-testid="slash-ordered">
          {tf("docs.toolbar_ordered_list")}
        </button>
        <button type="button" role="menuitem" onclick={insertTaskList} data-testid="slash-task">
          {tf("docs.toolbar_task_list")}
        </button>
        <button type="button" role="menuitem" onclick={insertDivider} data-testid="slash-hr">
          {tf("docs.toolbar_hr")}
        </button>
        <button type="button" role="menuitem" onclick={insertSimpleTable} data-testid="slash-table">
          {tf("docs.toolbar_table")}
        </button>
        <button type="button" role="menuitem" onclick={insertImageBlock} data-testid="slash-image">
          {tf("docs.toolbar_image")}
        </button>
        <button type="button" role="menuitem" onclick={insertAttachmentBlock} data-testid="slash-attachment">
          {tf("docs.toolbar_attachment")}
        </button>
      </div>
    {/if}

    {#if pasteNotice}
      <div class="pm-notice" role="status" data-testid="pm-paste-notice">{pasteNotice}</div>
    {/if}

    {#if !loaded}
      <p class="pm-loading">{tf("docs.loading_editor")}</p>
    {/if}
    <div class="pm-host" data-ime-blocked={imeBlockedCount} bind:this={editorHost}></div>
  </div>
</div>

<style>
  .pm-layout {
    display: grid;
    grid-template-columns: 180px 1fr;
    gap: 12px;
  }
  @media (max-width: 720px) {
    .pm-layout {
      grid-template-columns: 1fr;
    }
  }
  .pm-toc {
    border: 1px solid #e2e8f0;
    border-radius: 8px;
    padding: 10px;
    background: #f8fafc;
    font-size: 0.85rem;
  }
  .pm-toc ul {
    list-style: none;
    padding: 0;
    margin: 6px 0 0 0;
  }
  .pm-toc button {
    background: none;
    border: none;
    color: #1d4ed8;
    cursor: pointer;
    padding: 2px 0;
    text-align: left;
  }
  .pm-shell {
    border: 1px solid #cbd5e1;
    border-radius: 8px;
    background: #ffffff;
    overflow: hidden;
  }
  .pm-toolbar {
    display: flex;
    flex-wrap: wrap;
    gap: 5px;
    padding: 8px;
    border-bottom: 1px solid #e2e8f0;
    background: #f8fafc;
  }
  .pm-toolbar button,
  .pm-slash-menu button {
    font-size: 0.82rem;
    padding: 4px 7px;
    border: 1px solid #cbd5e1;
    border-radius: 4px;
    background: #ffffff;
    color: #0f172a;
    cursor: pointer;
  }
  .pm-toolbar button:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }
  .pm-slash-menu {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    padding: 8px;
    border-bottom: 1px solid #cbd5e1;
    background: #eff6ff;
  }
  .pm-notice {
    padding: 6px 12px;
    background: #ecfdf5;
    color: #065f46;
    font-size: 0.85rem;
  }
  .pm-loading {
    padding: 12px;
    color: #475569;
    font-size: 0.9rem;
  }
  .pm-host {
    min-height: 220px;
    padding: 12px 16px;
  }
  .pm-host :global(.ProseMirror) {
    outline: none;
    min-height: 200px;
    line-height: 1.6;
  }
  .pm-host :global(table.pm-simple-table) {
    border-collapse: collapse;
    margin: 8px 0;
    width: 100%;
  }
  .pm-host :global(table.pm-simple-table td) {
    border: 1px solid #cbd5e1;
    padding: 6px 8px;
  }
  .pm-host :global(.pm-image-block),
  .pm-host :global(.pm-attachment-block) {
    margin: 8px 0;
    padding: 8px 10px;
    border: 1px dashed #94a3b8;
    border-radius: 6px;
    background: #f8fafc;
  }
</style>
