<script module lang="ts">
  export type { DocBlockDTO } from "./prosemirrorHelpers";
</script>

<script lang="ts">
  import { onDestroy, onMount, tick, type Snippet } from "svelte";
  import { apiRequest, getCsrfToken } from "../api/client";
  import Icon from "../ui/Icon.svelte";
  import ActionMenu, { type ActionMenuItem } from "../ui/ActionMenu.svelte";
  import { liquidGlass, spotlight } from "../ui/liquidGlass";
  import {
    blocksToPmJson,
    genBlockUid,
    pmDocToBlocks,
    resolveCursorBlockInsertion,
    sanitizeImageSrc,
    sanitizeLinkHref,
    shouldOpenSlashMenu,
    type DocBlockDTO,
  } from "./prosemirrorHelpers";

  interface ProjectFileLite {
    file_uid: string;
    name: string;
    detected_mime: string;
    size_bytes: number;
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
  let linkAnchor = $state<HTMLDivElement | null>(null);
  let mediaAnchor = $state<HTMLDivElement | null>(null);
  let loaded = $state(false);
  let isComposing = $state(false);
  let slashOpen = $state(false);
  let slashTypedPos = $state<number | null>(null);
  let imeBlockedCount = $state(0);
  let pasteNotice = $state<string | null>(null);

  // Inline Link URL popover state
  let linkPopoverOpen = $state(false);
  let linkUrlDraft = $state("https://");
  let linkHasExisting = $state(false);
  let linkErrorMsg = $state<string | null>(null);
  let linkInputEl = $state<HTMLInputElement | null>(null);

  // Interactive Image & Attachment picker popover state
  let mediaPickerOpen = $state(false);
  let mediaPickerKind = $state<"image" | "attachment">("image");
  let mediaEditBlockPos = $state<number | null>(null);
  let mediaProjectFiles = $state.raw<ProjectFileLite[]>([]);
  let mediaFilesLoading = $state(false);
  let mediaUploading = $state(false);
  let mediaUrlDraft = $state("");
  let mediaAltDraft = $state("");
  let mediaFileUidDraft = $state("");
  let mediaFileNameDraft = $state("");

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

  const filteredProjectFiles = $derived.by(() => {
    if (mediaPickerKind === "image") {
      return mediaProjectFiles.filter((f) => f.detected_mime?.startsWith("image/"));
    }
    return mediaProjectFiles;
  });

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

  /**
   * Removes the `/` trigger character if the slash menu was opened by typing `/`
   * in a non-empty paragraph before inserting a new block.
   */
  function consumeSlashTriggerChar(tr: any): void {
    if (slashTypedPos === null || !pmView) return;
    const checkFrom = slashTypedPos;
    const checkTo = Math.min(checkFrom + 1, tr.doc.content.size);
    if (checkTo > checkFrom && tr.doc.textBetween(checkFrom, checkTo, "", "") === "/") {
      tr.delete(checkFrom, checkTo);
    }
    slashTypedPos = null;
  }

  function insertStructuredBlockAtCursor(dto: Omit<DocBlockDTO, "block_uid">): void {
    if (!pmView || !pmSchema || !pmState || !editable) return;
    const wrapped = pmSchema.nodeFromJSON(
      blocksToPmJson([{ ...dto, block_uid: genBlockUid() }]),
    );
    const blockNode = wrapped.child(0);
    let tr = pmView.state.tr;
    const target = resolveCursorBlockInsertion(pmView.state, slashTypedPos);
    if (target.replacedCurrentBlock) {
      slashTypedPos = null;
      tr = tr.replaceWith(target.from, target.to, blockNode);
    } else {
      consumeSlashTriggerChar(tr);
      const mappedPos = tr.mapping.map(target.from);
      tr = tr.insert(mappedPos, blockNode);
    }
    try {
      const focusTarget = Math.min(
        tr.doc.content.size,
        Math.max(1, target.replacedCurrentBlock ? target.from + 2 : tr.mapping.map(target.from) - blockNode.nodeSize + 2),
      );
      if (!blockNode.isAtom && pmState.Selection?.near) {
        tr = tr.setSelection(pmState.Selection.near(tr.doc.resolve(focusTarget), 1));
      }
    } catch {
      // Keep default selection if position resolution falls on an atom boundary.
    }
    pmView.dispatch(tr.scrollIntoView());
    pmView.focus();
    slashOpen = false;
  }

  function insertBulletList(): void {
    insertStructuredBlockAtCursor({
      block_type: "bullet_list",
      attrs: { items: [tf("docs.default_bullet_1"), tf("docs.default_bullet_2")] },
      content: [],
    });
  }

  function insertOrderedList(): void {
    insertStructuredBlockAtCursor({
      block_type: "ordered_list",
      attrs: { items: [tf("docs.default_step_1"), tf("docs.default_step_2")] },
      content: [],
    });
  }

  function insertTaskList(): void {
    insertStructuredBlockAtCursor({
      block_type: "task_list",
      attrs: { items: [{ text: tf("docs.default_task_1"), checked: false }] },
      content: [],
    });
  }

  function insertDivider(): void {
    insertStructuredBlockAtCursor({
      block_type: "horizontal_rule",
      attrs: {},
      content: [],
    });
  }

  function insertSimpleTable(): void {
    insertStructuredBlockAtCursor({
      block_type: "simple_table",
      attrs: {
        rows: [
          [tf("docs.default_table_col_1"), tf("docs.default_table_col_2")],
          [tf("docs.default_table_val_1"), tf("docs.default_table_val_2")],
        ],
      },
      content: [],
    });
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

  // ---- Interactive Link URL Popover ----
  function findActiveLinkRange(state: any): { from: number; to: number; href: string } | null {
    if (!pmSchema) return null;
    const linkType = pmSchema.marks.link;
    if (!linkType) return null;
    const { from, to, empty } = state.selection;
    const fromPos = state.selection.$from;
    if (!empty) {
      let foundHref = "";
      state.doc.nodesBetween(from, to, (node: any) => {
        if (!foundHref && node.isText) {
          const m = linkType.isInSet(node.marks);
          if (m?.attrs?.href) foundHref = String(m.attrs.href);
        }
      });
      return foundHref ? { from, to, href: foundHref } : null;
    }
    const directMark =
      linkType.isInSet(fromPos.marks()) ||
      (fromPos.nodeAfter ? linkType.isInSet(fromPos.nodeAfter.marks) : null) ||
      (fromPos.nodeBefore ? linkType.isInSet(fromPos.nodeBefore.marks) : null);
    if (!directMark) return null;
    const href = String(directMark.attrs?.href ?? "");
    const parent = fromPos.parent;
    const parentStart = fromPos.start();
    let segFrom = from;
    let segTo = to;
    parent.forEach((child: any, offset: number) => {
      const cStart = parentStart + offset;
      const cEnd = cStart + child.nodeSize;
      const m = linkType.isInSet(child.marks);
      if (m && String(m.attrs?.href ?? "") === href && cStart <= from && cEnd >= from) {
        segFrom = cStart;
        segTo = cEnd;
      }
    });
    return { from: segFrom, to: segTo, href };
  }

  function openLinkPopover(): void {
    if (!pmView || !editable) return;
    slashOpen = false;
    mediaPickerOpen = false;
    linkErrorMsg = null;
    const existing = findActiveLinkRange(pmView.state);
    if (existing) {
      linkUrlDraft = existing.href;
      linkHasExisting = true;
    } else {
      linkUrlDraft = "https://";
      linkHasExisting = false;
    }
    linkPopoverOpen = !linkPopoverOpen;
    if (linkPopoverOpen) {
      void tick().then(() => {
        linkInputEl?.focus();
        linkInputEl?.select();
      });
    }
  }

  function applyLinkFromPopover(ev?: Event): void {
    ev?.preventDefault();
    if (!pmView || !pmSchema || !editable) return;
    const safeHref = sanitizeLinkHref(linkUrlDraft);
    if (!safeHref) {
      linkErrorMsg = tf("docs.link_invalid_url");
      return;
    }
    const linkType = pmSchema.marks.link;
    const mark = linkType.create({ href: safeHref });
    const state = pmView.state;
    const existing = findActiveLinkRange(state);
    let tr = state.tr;
    if (!state.selection.empty) {
      tr = tr
        .removeMark(state.selection.from, state.selection.to, linkType)
        .addMark(state.selection.from, state.selection.to, mark);
    } else if (existing && existing.to > existing.from) {
      tr = tr
        .removeMark(existing.from, existing.to, linkType)
        .addMark(existing.from, existing.to, mark);
    } else {
      const textNode = pmSchema.text(safeHref, [mark]);
      tr = tr.replaceSelectionWith(textNode, false);
    }
    pmView.dispatch(tr);
    linkPopoverOpen = false;
    linkErrorMsg = null;
    pmView.focus();
  }

  function removeLinkFromPopover(): void {
    if (!pmView || !pmSchema || !editable) return;
    const linkType = pmSchema.marks.link;
    const state = pmView.state;
    const existing = findActiveLinkRange(state);
    if (!state.selection.empty) {
      pmView.dispatch(state.tr.removeMark(state.selection.from, state.selection.to, linkType));
    } else if (existing && existing.to > existing.from) {
      pmView.dispatch(state.tr.removeMark(existing.from, existing.to, linkType));
    }
    linkPopoverOpen = false;
    linkErrorMsg = null;
    pmView.focus();
  }

  // ---- Interactive Project File / URL Media Picker Popover ----
  async function loadProjectFilesForPicker(): Promise<void> {
    if (!projectUid) {
      mediaProjectFiles = [];
      return;
    }
    mediaFilesLoading = true;
    try {
      const res = await apiRequest<{ files?: ProjectFileLite[] }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/files`,
      );
      mediaProjectFiles = Array.isArray(res.files) ? res.files : [];
    } catch {
      mediaProjectFiles = [];
    } finally {
      mediaFilesLoading = false;
    }
  }

  function openMediaPicker(
    kind: "image" | "attachment",
    existingBlock?: { pos: number; attrs: Record<string, unknown> },
  ): void {
    if (!editable) return;
    slashOpen = false;
    linkPopoverOpen = false;
    mediaPickerKind = kind;
    if (existingBlock) {
      mediaEditBlockPos = existingBlock.pos;
      mediaFileUidDraft = String(existingBlock.attrs.file_uid ?? "");
      if (kind === "image") {
        mediaUrlDraft = String(existingBlock.attrs.src ?? "");
        mediaAltDraft = String(existingBlock.attrs.alt ?? "");
      } else {
        mediaFileNameDraft = String(existingBlock.attrs.file_name ?? "");
      }
    } else {
      mediaEditBlockPos = null;
      mediaFileUidDraft = "";
      mediaUrlDraft = "";
      mediaAltDraft = "";
      mediaFileNameDraft = "";
    }
    mediaPickerOpen = true;
    void loadProjectFilesForPicker();
  }

  function selectProjectFileInPicker(file: ProjectFileLite): void {
    mediaFileUidDraft = file.file_uid;
    if (mediaPickerKind === "image") {
      mediaUrlDraft = `/api/v1/projects/${encodeURIComponent(projectUid)}/files/${encodeURIComponent(file.file_uid)}/preview`;
      if (!mediaAltDraft.trim()) {
        mediaAltDraft = file.name;
      }
    } else {
      mediaFileNameDraft = file.name;
    }
  }

  async function uploadProjectFile(file: File): Promise<{ fileUid: string; previewSrc: string }> {
    const buf = new Uint8Array(await file.arrayBuffer());
    let fileUid = `file-${Date.now().toString(16)}`;
    let previewSrc = "";
    if (projectUid) {
      const initRes = await apiRequest<{ session_uid: string }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/uploads`,
        {
          method: "POST",
          csrf: true,
          body: {
            file_name: file.name || "upload.bin",
            declared_mime: file.type || "application/octet-stream",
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
      previewSrc = `/api/v1/projects/${encodeURIComponent(projectUid)}/files/${encodeURIComponent(fileUid)}/preview`;
    }
    return { fileUid, previewSrc };
  }

  async function handlePickerFileUpload(ev: Event): Promise<void> {
    const input = ev.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    if (!file || !editable) return;
    mediaUploading = true;
    try {
      const uploaded = await uploadProjectFile(file);
      mediaFileUidDraft = uploaded.fileUid;
      if (mediaPickerKind === "image") {
        mediaUrlDraft = uploaded.previewSrc;
        if (!mediaAltDraft.trim()) {
          mediaAltDraft = file.name;
        }
      } else {
        mediaFileNameDraft = file.name;
      }
      await loadProjectFilesForPicker();
    } catch {
      // Keep manual metadata inputs editable if offline/unavailable.
      if (!mediaFileNameDraft && mediaPickerKind === "attachment") {
        mediaFileNameDraft = file.name;
      }
      if (!mediaAltDraft && mediaPickerKind === "image") {
        mediaAltDraft = file.name;
      }
    } finally {
      mediaUploading = false;
      input.value = "";
    }
  }

  function confirmMediaPicker(ev?: Event): void {
    ev?.preventDefault();
    if (!pmView || !pmSchema || !editable) return;

    if (mediaPickerKind === "image") {
      const safeSrc = sanitizeImageSrc(mediaUrlDraft);
      const alt = mediaAltDraft.trim() || mediaFileUidDraft.trim();
      if (!safeSrc && !alt) return;
      const nextAttrs = {
        file_uid: mediaFileUidDraft.trim() || `img-${Date.now().toString(16)}`,
        alt: alt || safeSrc,
        src: safeSrc,
      };
      if (mediaEditBlockPos !== null) {
        const existingNode = pmView.state.doc.nodeAt(mediaEditBlockPos);
        if (existingNode?.type.name === "image") {
          pmView.dispatch(
            pmView.state.tr.setNodeMarkup(mediaEditBlockPos, undefined, {
              ...existingNode.attrs,
              ...nextAttrs,
            }),
          );
        }
      } else {
        insertStructuredBlockAtCursor({
          block_type: "image",
          attrs: nextAttrs,
          content: [],
        });
      }
    } else {
      const fileName = mediaFileNameDraft.trim() || mediaFileUidDraft.trim();
      if (!fileName) return;
      const nextAttrs = {
        file_uid: mediaFileUidDraft.trim() || `att-${Date.now().toString(16)}`,
        file_name: fileName,
      };
      if (mediaEditBlockPos !== null) {
        const existingNode = pmView.state.doc.nodeAt(mediaEditBlockPos);
        if (existingNode?.type.name === "attachment") {
          pmView.dispatch(
            pmView.state.tr.setNodeMarkup(mediaEditBlockPos, undefined, {
              ...existingNode.attrs,
              ...nextAttrs,
            }),
          );
        }
      } else {
        insertStructuredBlockAtCursor({
          block_type: "attachment",
          attrs: nextAttrs,
          content: [],
        });
      }
    }

    mediaPickerOpen = false;
    mediaEditBlockPos = null;
    pmView.focus();
  }

  function setBlockCmd(
    nodeName: "paragraph" | "heading" | "code_block",
    attrs: Record<string, unknown> = {},
  ): void {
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
    let fileUid = `img-${Date.now().toString(16)}`;
    let src = "";
    try {
      const uploaded = await uploadProjectFile(file);
      fileUid = uploaded.fileUid;
      src = uploaded.previewSrc;
    } catch {
      // Fallback to synthetic reference when upload endpoint is unavailable in isolated unit mode.
    }
    insertStructuredBlockAtCursor({
      block_type: "image",
      attrs: {
        file_uid: fileUid,
        alt: file.name || "pasted.png",
        src,
      },
      content: [],
    });
    pasteNotice = tf("docs.image_pasted");
  }

  // ---- Table Row / Column Mutation Helpers (Undoable Transactions) ----
  function mutateTableAtPos(
    getPos: () => number | undefined,
    op: "add_row" | "remove_row" | "add_col" | "remove_col",
  ): void {
    if (!pmView || !pmSchema || !editable) return;
    const tablePos = getPos();
    if (typeof tablePos !== "number") return;
    const tableNode = pmView.state.doc.nodeAt(tablePos);
    if (!tableNode || tableNode.type.name !== "simple_table") return;

    const currentRows: string[][] = [];
    for (let r = 0; r < tableNode.childCount; r++) {
      const rowNode = tableNode.child(r);
      const cells: string[] = [];
      for (let c = 0; c < rowNode.childCount; c++) {
        cells.push(rowNode.child(c).textContent ?? "");
      }
      currentRows.push(cells);
    }

    const colCount = Math.max(1, currentRows[0]?.length ?? 1);
    if (op === "add_row") {
      currentRows.push(Array.from({ length: colCount }, () => ""));
    } else if (op === "remove_row") {
      if (currentRows.length <= 1) return;
      currentRows.pop();
    } else if (op === "add_col") {
      for (const r of currentRows) r.push("");
    } else if (op === "remove_col") {
      if (colCount <= 1) return;
      for (const r of currentRows) r.pop();
    }

    const rebuilt = pmSchema
      .nodeFromJSON(
        blocksToPmJson([
          {
            block_uid: String(tableNode.attrs.block_uid || genBlockUid()),
            block_type: "simple_table",
            attrs: { rows: currentRows },
            content: [],
          },
        ]),
      )
      .child(0);

    pmView.dispatch(
      pmView.state.tr.replaceWith(tablePos, tablePos + tableNode.nodeSize, rebuilt),
    );
    pmView.focus();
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
    if (typeof window === "undefined" || (!slashOpen && !linkPopoverOpen && !mediaPickerOpen)) {
      return;
    }
    const onPointerDown = (ev: PointerEvent) => {
      const target = ev.target as Node | null;
      if (!target) return;
      if (slashOpen && slashAnchor && !slashAnchor.contains(target)) {
        slashOpen = false;
        slashTypedPos = null;
      }
      if (linkPopoverOpen && linkAnchor && !linkAnchor.contains(target)) {
        linkPopoverOpen = false;
      }
      if (mediaPickerOpen && mediaAnchor && !mediaAnchor.contains(target)) {
        mediaPickerOpen = false;
      }
    };
    const onKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === "Escape") {
        slashOpen = false;
        slashTypedPos = null;
        linkPopoverOpen = false;
        mediaPickerOpen = false;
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
      const [modelMod, stateMod, viewMod, commandsMod, keymapMod, historyMod, inputRulesMod] =
        await Promise.all([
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
            parseDOM: [
              {
                tag: "p",
                getAttrs: (dom: any) => ({ block_uid: dom.getAttribute("data-block-uid") || "" }),
              },
            ],
            toDOM: (node: any) => ["p", { "data-block-uid": node.attrs.block_uid || "" }, 0],
          },
          heading: {
            group: "block",
            content: "inline*",
            defining: true,
            attrs: { level: { default: 1 }, block_uid: blockUidAttr },
            parseDOM: [1, 2, 3].map((level) => ({
              tag: `h${level}`,
              getAttrs: (dom: any) => ({
                level,
                block_uid: dom.getAttribute("data-block-uid") || "",
              }),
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
            parseDOM: [
              {
                tag: "blockquote",
                getAttrs: (dom: any) => ({ block_uid: dom.getAttribute("data-block-uid") || "" }),
              },
            ],
            toDOM: (node: any) => [
              "blockquote",
              { "data-block-uid": node.attrs.block_uid || "" },
              0,
            ],
          },
          code_block: {
            group: "block",
            content: "text*",
            marks: "",
            code: true,
            defining: true,
            attrs: { language: { default: "text" }, block_uid: blockUidAttr },
            parseDOM: [
              {
                tag: "pre",
                preserveWhitespace: "full",
                getAttrs: (dom: any) => ({ block_uid: dom.getAttribute("data-block-uid") || "" }),
              },
            ],
            toDOM: (node: any) => [
              "pre",
              { "data-block-uid": node.attrs.block_uid || "" },
              ["code", 0],
            ],
          },
          horizontal_rule: {
            group: "block",
            atom: true,
            attrs: { block_uid: blockUidAttr },
            parseDOM: [
              {
                tag: "hr",
                getAttrs: (dom: any) => ({ block_uid: dom.getAttribute("data-block-uid") || "" }),
              },
            ],
            toDOM: (node: any) => ["hr", { "data-block-uid": node.attrs.block_uid || "" }],
          },
          list_item: {
            content: "inline*",
            defining: true,
            parseDOM: [{ tag: "li:not(.pm-task-item)" }],
            toDOM: () => ["li", 0],
          },
          bullet_list: {
            group: "block",
            content: "list_item+",
            attrs: { block_uid: blockUidAttr },
            parseDOM: [
              {
                tag: "ul:not(.pm-task-list)",
                getAttrs: (dom: any) => ({ block_uid: dom.getAttribute("data-block-uid") || "" }),
              },
            ],
            toDOM: (node: any) => [
              "ul",
              {
                "data-block-uid": node.attrs.block_uid || "",
                "data-block-type": "bullet_list",
              },
              0,
            ],
          },
          ordered_list: {
            group: "block",
            content: "list_item+",
            attrs: { block_uid: blockUidAttr },
            parseDOM: [
              {
                tag: "ol",
                getAttrs: (dom: any) => ({ block_uid: dom.getAttribute("data-block-uid") || "" }),
              },
            ],
            toDOM: (node: any) => [
              "ol",
              {
                "data-block-uid": node.attrs.block_uid || "",
                "data-block-type": "ordered_list",
              },
              0,
            ],
          },
          task_item: {
            content: "inline*",
            defining: true,
            attrs: { checked: { default: false } },
            parseDOM: [
              {
                tag: "li.pm-task-item",
                getAttrs: (dom: any) => ({
                  checked: dom.getAttribute("data-checked") === "true",
                }),
              },
            ],
            toDOM: (node: any) => [
              "li",
              {
                class: "pm-task-item",
                "data-checked": node.attrs.checked ? "true" : "false",
              },
              0,
            ],
          },
          task_list: {
            group: "block",
            content: "task_item+",
            attrs: { block_uid: blockUidAttr },
            parseDOM: [
              {
                tag: "ul.pm-task-list",
                getAttrs: (dom: any) => ({ block_uid: dom.getAttribute("data-block-uid") || "" }),
              },
            ],
            toDOM: (node: any) => [
              "ul",
              {
                "data-block-uid": node.attrs.block_uid || "",
                "data-block-type": "task_list",
                class: "pm-task-list",
              },
              0,
            ],
          },
          table_cell: {
            content: "inline*",
            isolating: true,
            parseDOM: [{ tag: "td" }, { tag: "th" }],
            toDOM: () => ["td", 0],
          },
          table_row: {
            content: "table_cell+",
            parseDOM: [{ tag: "tr" }],
            toDOM: () => ["tr", 0],
          },
          simple_table: {
            group: "block",
            content: "table_row+",
            attrs: { block_uid: blockUidAttr },
            parseDOM: [
              {
                tag: "table.pm-simple-table",
                getAttrs: (dom: any) => ({ block_uid: dom.getAttribute("data-block-uid") || "" }),
              },
            ],
            toDOM: (node: any) => [
              "table",
              {
                "data-block-uid": node.attrs.block_uid || "",
                "data-block-type": "simple_table",
                class: "pm-simple-table",
              },
              ["tbody", 0],
            ],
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
                {
                  "data-block-uid": node.attrs.block_uid || "",
                  "data-block-type": "image",
                  class: "pm-image-block",
                },
                ...children,
              ];
            },
          },
          attachment: {
            group: "block",
            atom: true,
            attrs: {
              file_uid: { default: "" },
              file_name: { default: "" },
              block_uid: blockUidAttr,
            },
            toDOM: (node: any) => [
              "div",
              {
                "data-block-uid": node.attrs.block_uid || "",
                "data-block-type": "attachment",
                class: "pm-attachment-block",
              },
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
            parseDOM: [
              {
                tag: "a[href]",
                getAttrs: (dom: any) => ({
                  href: sanitizeLinkHref(dom.getAttribute("href") || ""),
                }),
              },
            ],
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

      // Custom Enter & Tab key commands for editable lists, task lists, and simple tables
      const handleEnterInListOrTable = (state: any, dispatch?: any): boolean => {
        const { empty } = state.selection;
        const fromPos = state.selection.$from;
        if (!empty) return false;
        const parentName = fromPos.parent.type.name;
        if (parentName !== "list_item" && parentName !== "task_item") {
          return false;
        }
        const listDepth = fromPos.depth - 1;
        if (listDepth < 1) return false;
        const listNode = fromPos.node(listDepth);
        const itemIndex = fromPos.index(listDepth);
        const isEmptyItem = fromPos.parent.content.size === 0;

        if (isEmptyItem) {
          // Empty item on Enter exits the list into a clean paragraph below (or converts 1-item list)
          if (dispatch) {
            const para = pmSchema.nodes.paragraph.create({ block_uid: genBlockUid() });
            if (listNode.childCount === 1) {
              const listStart = fromPos.before(listDepth);
              const listEnd = fromPos.after(listDepth);
              let tr = state.tr.replaceWith(listStart, listEnd, para);
              tr = tr.setSelection(stateMod.TextSelection.near(tr.doc.resolve(listStart + 1)));
              dispatch(tr.scrollIntoView());
            } else if (itemIndex === listNode.childCount - 1) {
              const itemStart = fromPos.before(fromPos.depth);
              const itemEnd = fromPos.after(fromPos.depth);
              let tr = state.tr.delete(itemStart, itemEnd);
              const afterList = tr.mapping.map(fromPos.after(listDepth));
              tr = tr.insert(afterList, para);
              tr = tr.setSelection(stateMod.TextSelection.near(tr.doc.resolve(afterList + 1)));
              dispatch(tr.scrollIntoView());
            } else {
              let tr = state.tr.split(fromPos.pos, 1, [
                {
                  type: pmSchema.nodes[parentName],
                  attrs: parentName === "task_item" ? { checked: false } : {},
                },
              ]);
              dispatch(tr.scrollIntoView());
            }
          }
          return true;
        }

        if (dispatch) {
          const nextAttrs = parentName === "task_item" ? { checked: false } : {};
          const tr = state.tr.split(fromPos.pos, 1, [{ type: pmSchema.nodes[parentName], attrs: nextAttrs }]);
          dispatch(tr.scrollIntoView());
        }
        return true;
      };

      const moveTableCellFocus = (dir: 1 | -1) => (state: any, dispatch?: any): boolean => {
        const fromPos = state.selection.$from;
        let cellDepth = -1;
        for (let d = fromPos.depth; d >= 1; d--) {
          if (fromPos.node(d).type.name === "table_cell") {
            cellDepth = d;
            break;
          }
        }
        if (cellDepth < 2) return false;
        const rowDepth = cellDepth - 1;
        const tableDepth = rowDepth - 1;
        if (tableDepth < 1 || fromPos.node(tableDepth).type.name !== "simple_table") return false;

        const tableNode = fromPos.node(tableDepth);
        const tableStart = fromPos.start(tableDepth);
        const cellPositions: number[] = [];
        tableNode.descendants((n: any, pos: number) => {
          if (n.type.name === "table_cell") {
            cellPositions.push(tableStart + pos + 1);
            return false;
          }
          return true;
        });
        const curCellInsidePos = fromPos.start(cellDepth);
        const curIdx = cellPositions.indexOf(curCellInsidePos);
        if (curIdx < 0) return false;
        const nextIdx = curIdx + dir;
        if (nextIdx >= 0 && nextIdx < cellPositions.length) {
          if (dispatch) {
            const targetPos = cellPositions[nextIdx]!;
            dispatch(
              state.tr
                .setSelection(stateMod.TextSelection.near(state.doc.resolve(targetPos)))
                .scrollIntoView(),
            );
          }
          return true;
        }
        if (dir === 1 && nextIdx >= cellPositions.length) {
          // Tab at last cell appends a new row automatically
          if (dispatch) {
            const colCount = tableNode.child(0)?.childCount ?? 1;
            const cells = Array.from({ length: colCount }, () =>
              pmSchema.nodes.table_cell.create(),
            );
            const newRow = pmSchema.nodes.table_row.create(null, cells);
            const insertAt = fromPos.end(tableDepth);
            let tr = state.tr.insert(insertAt, newRow);
            tr = tr.setSelection(stateMod.TextSelection.near(tr.doc.resolve(insertAt + 2)));
            dispatch(tr.scrollIntoView());
          }
          return true;
        }
        return true;
      };

      const mdRules = inputRulesMod.inputRules({
        rules: [
          inputRulesMod.textblockTypeInputRule(
            /^(#{1,3})\s$/,
            pmSchema.nodes.heading,
            (m: RegExpExecArray) => ({
              level: m[1]?.length ?? 1,
              block_uid: genBlockUid(),
            }),
          ),
          inputRulesMod.wrappingInputRule(/^\s*>\s$/, pmSchema.nodes.blockquote, () => ({
            block_uid: genBlockUid(),
          })),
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
            Enter: handleEnterInListOrTable,
            Tab: moveTableCellFocus(1),
            "Shift-Tab": moveTableCellFocus(-1),
            "Mod-z": historyMod.undo,
            "Mod-y": historyMod.redo,
            "Mod-Shift-z": historyMod.redo,
            "Mod-b": commandsMod.toggleMark(pmSchema.marks.strong),
            "Mod-i": commandsMod.toggleMark(pmSchema.marks.em),
            "Mod-`": commandsMod.toggleMark(pmSchema.marks.code),
            "Mod-k": () => {
              openLinkPopover();
              return true;
            },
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
        nodeViews: {
          task_item(initialNode: any, view: any, getPos: () => number | undefined) {
            let curNode = initialNode;
            const li = document.createElement("li");
            li.className = "pm-task-item";
            li.setAttribute("data-checked", curNode.attrs.checked ? "true" : "false");

            const checkWrap = document.createElement("span");
            checkWrap.className = "pm-task-check-wrap";
            checkWrap.contentEditable = "false";

            const checkbox = document.createElement("input");
            checkbox.type = "checkbox";
            checkbox.className = "pm-task-checkbox";
            checkbox.checked = Boolean(curNode.attrs.checked);
            checkbox.setAttribute("aria-label", tf("docs.task_item_toggle"));
            checkbox.addEventListener("mousedown", (e) => e.stopPropagation());
            checkbox.addEventListener("change", () => {
              if (!editable) {
                checkbox.checked = Boolean(curNode.attrs.checked);
                return;
              }
              const pos = getPos();
              if (typeof pos !== "number") return;
              view.dispatch(
                view.state.tr.setNodeMarkup(pos, undefined, {
                  ...curNode.attrs,
                  checked: checkbox.checked,
                }),
              );
            });
            checkWrap.appendChild(checkbox);

            const contentSpan = document.createElement("span");
            contentSpan.className = "pm-task-content";

            li.appendChild(checkWrap);
            li.appendChild(contentSpan);

            return {
              dom: li,
              contentDOM: contentSpan,
              update(nextNode: any) {
                if (nextNode.type.name !== "task_item") return false;
                curNode = nextNode;
                const checked = Boolean(curNode.attrs.checked);
                li.setAttribute("data-checked", checked ? "true" : "false");
                if (checkbox.checked !== checked) {
                  checkbox.checked = checked;
                }
                checkbox.setAttribute("aria-label", tf("docs.task_item_toggle"));
                return true;
              },
              stopEvent(event: Event) {
                return event.target === checkbox || checkWrap.contains(event.target as Node);
              },
            };
          },
          simple_table(initialNode: any, _view: any, getPos: () => number | undefined) {
            let curNode = initialNode;
            const wrap = document.createElement("div");
            wrap.className = "pm-table-widget";
            wrap.setAttribute("data-block-uid", curNode.attrs.block_uid || "");
            wrap.setAttribute("data-block-type", "simple_table");

            const tbl = document.createElement("table");
            tbl.className = "pm-simple-table";
            const tbody = document.createElement("tbody");
            tbl.appendChild(tbody);
            wrap.appendChild(tbl);

            const controls = document.createElement("div");
            controls.className = "pm-table-controls";
            controls.contentEditable = "false";

            const makeBtn = (
              labelKey: string,
              op: "add_row" | "remove_row" | "add_col" | "remove_col",
              testId: string,
            ) => {
              const btn = document.createElement("button");
              btn.type = "button";
              btn.className = "pm-table-ctrl-btn";
              btn.textContent = tf(labelKey);
              btn.setAttribute("data-testid", testId);
              btn.addEventListener("mousedown", (e) => {
                e.preventDefault();
                e.stopPropagation();
              });
              btn.addEventListener("click", (e) => {
                e.preventDefault();
                e.stopPropagation();
                mutateTableAtPos(getPos, op);
              });
              return btn;
            };

            controls.appendChild(makeBtn("docs.table_add_row", "add_row", "pm-table-add-row"));
            controls.appendChild(makeBtn("docs.table_remove_row", "remove_row", "pm-table-del-row"));
            controls.appendChild(makeBtn("docs.table_add_col", "add_col", "pm-table-add-col"));
            controls.appendChild(makeBtn("docs.table_remove_col", "remove_col", "pm-table-del-col"));
            wrap.appendChild(controls);

            return {
              dom: wrap,
              contentDOM: tbody,
              update(nextNode: any) {
                if (nextNode.type.name !== "simple_table") return false;
                curNode = nextNode;
                wrap.setAttribute("data-block-uid", curNode.attrs.block_uid || "");
                return true;
              },
              stopEvent(event: Event) {
                return controls.contains(event.target as Node);
              },
            };
          },
          image(initialNode: any, _view: any, getPos: () => number | undefined) {
            let curNode = initialNode;
            const fig = document.createElement("figure");
            fig.className = "pm-image-block";
            fig.contentEditable = "false";

            const render = () => {
              fig.setAttribute("data-block-uid", curNode.attrs.block_uid || "");
              fig.setAttribute("data-block-type", "image");
              fig.replaceChildren();
              const safeSrc = sanitizeImageSrc(String(curNode.attrs.src ?? ""));
              const alt = String(curNode.attrs.alt || curNode.attrs.file_uid || "image");
              if (safeSrc) {
                const img = document.createElement("img");
                img.src = safeSrc;
                img.alt = alt;
                img.className = "pm-image-el";
                fig.appendChild(img);
              }
              const footer = document.createElement("div");
              footer.className = "pm-media-caption-row";
              const cap = document.createElement("figcaption");
              cap.textContent = alt;
              footer.appendChild(cap);
              const editBtn = document.createElement("button");
              editBtn.type = "button";
              editBtn.className = "pm-table-ctrl-btn";
              editBtn.textContent = tf("docs.media_edit_btn");
              editBtn.addEventListener("click", (e) => {
                e.preventDefault();
                e.stopPropagation();
                const pos = getPos();
                if (typeof pos === "number" && editable) {
                  openMediaPicker("image", { pos, attrs: curNode.attrs });
                }
              });
              footer.appendChild(editBtn);
              fig.appendChild(footer);
            };
            render();

            return {
              dom: fig,
              update(nextNode: any) {
                if (nextNode.type.name !== "image") return false;
                curNode = nextNode;
                render();
                return true;
              },
              stopEvent() {
                return true;
              },
            };
          },
          attachment(initialNode: any, _view: any, getPos: () => number | undefined) {
            let curNode = initialNode;
            const box = document.createElement("div");
            box.className = "pm-attachment-block";
            box.contentEditable = "false";

            const render = () => {
              box.setAttribute("data-block-uid", curNode.attrs.block_uid || "");
              box.setAttribute("data-block-type", "attachment");
              box.replaceChildren();
              const row = document.createElement("div");
              row.className = "pm-media-caption-row";
              const label = document.createElement("span");
              const fileUid = String(curNode.attrs.file_uid ?? "");
              const fileName = String(curNode.attrs.file_name || fileUid || "attachment");
              if (projectUid && fileUid && !fileUid.startsWith("att-")) {
                const link = document.createElement("a");
                link.href = `/api/v1/projects/${encodeURIComponent(projectUid)}/files/${encodeURIComponent(fileUid)}/download`;
                link.textContent = fileName;
                link.target = "_blank";
                link.rel = "noopener noreferrer";
                row.appendChild(link);
              } else {
                label.textContent = fileName;
                row.appendChild(label);
              }
              const editBtn = document.createElement("button");
              editBtn.type = "button";
              editBtn.className = "pm-table-ctrl-btn";
              editBtn.textContent = tf("docs.media_edit_btn");
              editBtn.addEventListener("click", (e) => {
                e.preventDefault();
                e.stopPropagation();
                const pos = getPos();
                if (typeof pos === "number" && editable) {
                  openMediaPicker("attachment", { pos, attrs: curNode.attrs });
                }
              });
              row.appendChild(editBtn);
              box.appendChild(row);
            };
            render();

            return {
              dom: box,
              update(nextNode: any) {
                if (nextNode.type.name !== "attachment") return false;
                curNode = nextNode;
                render();
                return true;
              },
              stopEvent() {
                return true;
              },
            };
          },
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
          keydown: (view: any, ev: KeyboardEvent) => {
            if (isComposing || ev.isComposing || ev.keyCode === 229) {
              if (ev.key === "Enter") {
                imeBlockedCount += 1;
                ev.preventDefault();
                ev.stopPropagation();
                return true;
              }
              return false;
            }
            if (ev.key === "/" && !ev.ctrlKey && !ev.metaKey && !ev.altKey) {
              const sel = view.state.selection;
              const fromPos = sel.$from;
              const inCodeBlock = Boolean(fromPos.parent?.type?.spec?.code);
              const linkType = pmSchema?.marks?.link;
              const hasLinkMark = Boolean(
                linkType &&
                  (linkType.isInSet(fromPos.marks()) ||
                    (fromPos.nodeBefore && linkType.isInSet(fromPos.nodeBefore.marks))),
              );
              const textBeforeCursorInBlock = fromPos.parent
                ? fromPos.parent.textBetween(0, fromPos.parentOffset, "\0", "\0")
                : "";
              if (
                shouldOpenSlashMenu({
                  editable,
                  selectionEmpty: sel.empty,
                  inCodeBlock,
                  hasLinkMark,
                  textBeforeCursorInBlock,
                })
              ) {
                slashTypedPos = sel.from;
                slashOpen = true;
                linkPopoverOpen = false;
                mediaPickerOpen = false;
              }
            } else if (ev.key === "Escape" && slashOpen) {
              slashOpen = false;
              slashTypedPos = null;
            } else if (slashOpen && ev.key.length === 1 && ev.key !== "/") {
              slashOpen = false;
              slashTypedPos = null;
            }
            return false;
          },
          paste: (_view: any, ev: ClipboardEvent) => {
            if (!editable || !ev.clipboardData) return false;
            const imgFile = Array.from(ev.clipboardData.files ?? []).find((f) =>
              f.type.startsWith("image/"),
            );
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
      <aside
        class="pm-toc nk-sheet liquid-glass"
        use:liquidGlass
        aria-label={tf("docs.toc_title")}
        data-testid="doc-toc"
      >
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

            <div class="pm-pop-anchor" bind:this={linkAnchor}>
              <button
                type="button"
                class="nk-icon-btn nk-icon-btn--sm"
                class:is-active={linkPopoverOpen}
                disabled={!editable}
                aria-expanded={linkPopoverOpen}
                aria-label={tf("docs.toolbar_link")}
                title={tf("docs.toolbar_link")}
                onclick={openLinkPopover}
                data-testid="pm-btn-link"
              >
                <Icon name="link" size={15} />
              </button>

              {#if linkPopoverOpen && editable}
                <div
                  class="pm-popover liquid-glass-menu nk-materialize"
                  role="dialog"
                  aria-label={tf("docs.link_popover_title")}
                  data-testid="pm-link-popover"
                >
                  <form class="pm-pop-form" onsubmit={applyLinkFromPopover}>
                    <div class="pm-pop-head">{tf("docs.link_popover_title")}</div>
                    <input
                      bind:this={linkInputEl}
                      class="nk-input"
                      type="text"
                      aria-label={tf("docs.link_url_placeholder")}
                      placeholder={tf("docs.link_url_placeholder")}
                      bind:value={linkUrlDraft}
                      data-testid="pm-link-url-input"
                    />
                    {#if linkErrorMsg}
                      <p class="pm-pop-err" role="alert">{linkErrorMsg}</p>
                    {/if}
                    <div class="pm-pop-actions">
                      {#if linkHasExisting}
                        <button
                          type="button"
                          class="nk-btn-ghost pm-danger-btn"
                          onclick={removeLinkFromPopover}
                          data-testid="pm-link-remove-btn"
                        >
                          {tf("docs.link_remove_btn")}
                        </button>
                      {/if}
                      <button
                        type="submit"
                        class="nk-button nk-button-primary"
                        data-testid="pm-link-apply-btn"
                      >
                        {tf("docs.link_apply_btn")}
                      </button>
                    </div>
                  </form>
                </div>
              {/if}
            </div>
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
              aria-label={`H1 ${tf("docs.toolbar_h1")}`}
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
              aria-label={`H2 ${tf("docs.toolbar_h2")}`}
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
              aria-label={`H3 ${tf("docs.toolbar_h3")}`}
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
              onclick={() => {
                slashTypedPos = null;
                slashOpen = !slashOpen;
              }}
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
                <button
                  type="button"
                  role="menuitem"
                  class="pm-slash-item"
                  onclick={insertBulletList}
                  data-testid="slash-bullet"
                >
                  <Icon name="list" size={15} />
                  <span>{tf("docs.toolbar_bullet_list")}</span>
                </button>
                <button
                  type="button"
                  role="menuitem"
                  class="pm-slash-item"
                  onclick={insertOrderedList}
                  data-testid="slash-ordered"
                >
                  <Icon name="list-ordered" size={15} />
                  <span>{tf("docs.toolbar_ordered_list")}</span>
                </button>
                <button
                  type="button"
                  role="menuitem"
                  class="pm-slash-item"
                  onclick={insertTaskList}
                  data-testid="slash-task"
                >
                  <Icon name="list-todo" size={15} />
                  <span>{tf("docs.toolbar_task_list")}</span>
                </button>
                <button
                  type="button"
                  role="menuitem"
                  class="pm-slash-item"
                  onclick={insertDivider}
                  data-testid="slash-hr"
                >
                  <Icon name="sliders" size={15} />
                  <span>{tf("docs.toolbar_hr")}</span>
                </button>
                <button
                  type="button"
                  role="menuitem"
                  class="pm-slash-item"
                  onclick={insertSimpleTable}
                  data-testid="slash-table"
                >
                  <Icon name="table" size={15} />
                  <span>{tf("docs.toolbar_table")}</span>
                </button>
                <button
                  type="button"
                  role="menuitem"
                  class="pm-slash-item"
                  onclick={() => openMediaPicker("image")}
                  data-testid="slash-image"
                >
                  <Icon name="file" size={15} />
                  <span>{tf("docs.toolbar_image")}</span>
                </button>
                <button
                  type="button"
                  role="menuitem"
                  class="pm-slash-item"
                  onclick={() => openMediaPicker("attachment")}
                  data-testid="slash-attachment"
                >
                  <Icon name="paperclip" size={15} />
                  <span>{tf("docs.toolbar_attachment")}</span>
                </button>
              </div>
            {/if}
          </div>

          <div class="pm-tb-group pm-pop-anchor" bind:this={mediaAnchor}>
            <button
              type="button"
              class="nk-icon-btn nk-icon-btn--sm"
              class:is-active={mediaPickerOpen && mediaPickerKind === "image"}
              disabled={!editable}
              aria-expanded={mediaPickerOpen && mediaPickerKind === "image"}
              aria-label={tf("docs.toolbar_image")}
              title={tf("docs.toolbar_image")}
              onclick={() => openMediaPicker("image")}
              data-testid="pm-btn-image"
            >
              <Icon name="file" size={15} />
            </button>
            <button
              type="button"
              class="nk-icon-btn nk-icon-btn--sm"
              class:is-active={mediaPickerOpen && mediaPickerKind === "attachment"}
              disabled={!editable}
              aria-expanded={mediaPickerOpen && mediaPickerKind === "attachment"}
              aria-label={tf("docs.toolbar_attachment")}
              title={tf("docs.toolbar_attachment")}
              onclick={() => openMediaPicker("attachment")}
              data-testid="pm-btn-attachment"
            >
              <Icon name="paperclip" size={15} />
            </button>

            {#if mediaPickerOpen && editable}
              <div
                class="pm-popover pm-media-popover liquid-glass-menu nk-materialize"
                role="dialog"
                aria-label={mediaPickerKind === "image"
                  ? tf("docs.media_picker_image_title")
                  : tf("docs.media_picker_attachment_title")}
                data-testid="pm-media-picker"
              >
                <form class="pm-pop-form" onsubmit={confirmMediaPicker}>
                  <div class="pm-pop-head">
                    {mediaPickerKind === "image"
                      ? tf("docs.media_picker_image_title")
                      : tf("docs.media_picker_attachment_title")}
                  </div>

                {#if projectUid}
                  <div class="pm-media-sec">
                    <span class="pm-media-label">{tf("docs.media_project_files_label")}</span>
                    {#if mediaFilesLoading}
                      <span class="nk-muted pm-media-hint">{tf("docs.loading_editor")}</span>
                    {:else if filteredProjectFiles.length === 0}
                      <span class="nk-muted pm-media-hint">{tf("docs.media_project_files_empty")}</span>
                    {:else}
                      <ul class="pm-media-files" data-testid="pm-media-project-files">
                        {#each filteredProjectFiles as pf (pf.file_uid)}
                          <li>
                            <button
                              type="button"
                              class="pm-media-file-btn"
                              class:is-selected={mediaFileUidDraft === pf.file_uid}
                              onclick={() => selectProjectFileInPicker(pf)}
                              data-testid={`pm-pick-file-${pf.file_uid}`}
                            >
                              <span class="pm-media-file-name">{pf.name}</span>
                              <span class="pm-media-file-uid">{pf.file_uid}</span>
                            </button>
                          </li>
                        {/each}
                      </ul>
                    {/if}
                  </div>
                {/if}

                <label class="pm-media-sec">
                  <span class="pm-media-label">
                    {mediaUploading ? tf("docs.media_uploading") : tf("docs.media_upload_label")}
                  </span>
                  <input
                    type="file"
                    accept={mediaPickerKind === "image" ? "image/*" : undefined}
                    disabled={mediaUploading}
                    onchange={(e) => void handlePickerFileUpload(e)}
                    data-testid="pm-media-upload-input"
                  />
                </label>

                {#if mediaPickerKind === "image"}
                  <label class="pm-media-sec">
                    <span class="pm-media-label">{tf("docs.media_image_url_label")}</span>
                    <input
                      class="nk-input"
                      type="text"
                      placeholder={tf("docs.media_image_url_placeholder")}
                      bind:value={mediaUrlDraft}
                      data-testid="pm-media-url-input"
                    />
                  </label>
                  <label class="pm-media-sec">
                    <span class="pm-media-label">{tf("docs.media_image_alt_label")}</span>
                    <input
                      class="nk-input"
                      type="text"
                      placeholder={tf("docs.media_image_alt_placeholder")}
                      bind:value={mediaAltDraft}
                      data-testid="pm-media-alt-input"
                    />
                  </label>
                {:else}
                  <label class="pm-media-sec">
                    <span class="pm-media-label">{tf("docs.media_attachment_uid_label")}</span>
                    <input
                      class="nk-input"
                      type="text"
                      placeholder={tf("docs.media_attachment_uid_placeholder")}
                      bind:value={mediaFileUidDraft}
                      data-testid="pm-media-uid-input"
                    />
                  </label>
                  <label class="pm-media-sec">
                    <span class="pm-media-label">{tf("docs.media_attachment_name_label")}</span>
                    <input
                      class="nk-input"
                      type="text"
                      placeholder={tf("docs.media_attachment_name_placeholder")}
                      bind:value={mediaFileNameDraft}
                      data-testid="pm-media-name-input"
                    />
                  </label>
                {/if}

                <div class="pm-pop-actions">
                  <button
                    type="button"
                    class="nk-btn-ghost"
                    onclick={() => (mediaPickerOpen = false)}
                    data-testid="pm-media-cancel-btn"
                  >
                    {tf("docs.media_cancel_btn")}
                  </button>
                  <button
                    type="submit"
                    class="nk-button nk-button-primary"
                    disabled={mediaUploading ||
                      (mediaPickerKind === "image"
                        ? !sanitizeImageSrc(mediaUrlDraft) && !mediaAltDraft.trim()
                        : !mediaFileNameDraft.trim() && !mediaFileUidDraft.trim())}
                    data-testid="pm-media-insert-btn"
                  >
                    {mediaEditBlockPos !== null
                      ? tf("docs.media_update_btn")
                      : tf("docs.media_insert_btn")}
                  </button>
                </div>
                </form>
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

  .pm-slash-anchor,
  .pm-pop-anchor {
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

  .pm-popover {
    position: absolute;
    top: calc(100% + 0.4rem);
    left: 0;
    z-index: 65;
    width: 19rem;
    padding: 0.75rem;
    display: flex;
    flex-direction: column;
    gap: 0.55rem;
  }

  .pm-media-popover {
    width: 22rem;
  }

  .pm-pop-form {
    display: flex;
    flex-direction: column;
    gap: 0.55rem;
  }

  .pm-pop-head {
    font-size: 0.84rem;
    font-weight: 650;
    color: var(--nk-text);
  }

  .pm-pop-err {
    margin: 0;
    font-size: 0.78rem;
    color: var(--nk-danger);
  }

  .pm-pop-actions {
    display: flex;
    justify-content: flex-end;
    align-items: center;
    gap: 0.4rem;
  }

  .pm-danger-btn {
    color: var(--nk-danger);
  }

  .pm-media-sec {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
  }

  .pm-media-label {
    font-size: 0.76rem;
    font-weight: 600;
    color: var(--nk-text-muted);
  }

  .pm-media-hint {
    font-size: 0.78rem;
  }

  .pm-media-files {
    list-style: none;
    margin: 0;
    padding: 0;
    max-height: 7.5rem;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 0.2rem;
    border: 1px solid var(--nk-hairline);
    border-radius: var(--nk-radius-sm);
    padding: 0.25rem;
  }

  .pm-media-file-btn {
    font: inherit;
    width: 100%;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.4rem;
    padding: 0.3rem 0.45rem;
    border: none;
    border-radius: 6px;
    background: transparent;
    color: var(--nk-text);
    font-size: 0.8rem;
    cursor: pointer;
    text-align: left;
  }

  .pm-media-file-btn:hover,
  .pm-media-file-btn.is-selected {
    background: var(--nk-accent-soft);
    color: var(--nk-accent);
  }

  .pm-media-file-name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .pm-media-file-uid {
    font-family: var(--nk-font-mono);
    font-size: 0.7rem;
    color: var(--nk-text-muted);
    flex-shrink: 0;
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

  .pm-host :global(.pm-task-item) {
    display: flex;
    align-items: flex-start;
    gap: 0.5rem;
  }

  .pm-host :global(.pm-task-check-wrap) {
    display: inline-flex;
    align-items: center;
    padding-top: 0.32rem;
    flex-shrink: 0;
  }

  .pm-host :global(.pm-task-checkbox) {
    width: 15px;
    height: 15px;
    accent-color: var(--nk-accent);
    cursor: pointer;
  }

  .pm-host :global(.pm-task-content) {
    flex: 1 1 auto;
    min-width: 1rem;
  }

  .pm-host :global(.pm-task-item[data-checked="true"] .pm-task-content) {
    text-decoration: line-through;
    color: var(--nk-text-muted);
  }

  .pm-host :global(.pm-table-widget) {
    margin: 0.9em 0;
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
  }

  .pm-host :global(table.pm-simple-table) {
    border-collapse: collapse;
    width: 100%;
    font-size: 0.9rem;
  }

  .pm-host :global(table.pm-simple-table td) {
    border: 1px solid var(--nk-hairline);
    padding: 0.45rem 0.7rem;
    min-width: 3.5rem;
    vertical-align: top;
  }

  .pm-host :global(.pm-table-controls) {
    display: inline-flex;
    flex-wrap: wrap;
    gap: 0.3rem;
  }

  .pm-host :global(.pm-table-ctrl-btn) {
    font: inherit;
    font-size: 0.74rem;
    padding: 0.16rem 0.5rem;
    border: 1px solid var(--nk-hairline);
    border-radius: 6px;
    background: var(--nk-surface-subtle);
    color: var(--nk-text-muted);
    cursor: pointer;
  }

  .pm-host :global(.pm-table-ctrl-btn:hover) {
    background: var(--nk-surface-hover);
    color: var(--nk-text);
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

  .pm-host :global(.pm-media-caption-row) {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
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
