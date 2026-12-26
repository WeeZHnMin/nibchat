import { PanelView } from "../app/views";
import { invoke } from "@tauri-apps/api/core";
import { icon } from "../app/icons";
import { formatFileSize } from "../ui/format";

const PAGE_SIZES = [10, 20, 50, 100];
const PAGE_SIZE_KEY = "nibchat.kb.pageSize";

function loadPageSize() {
  try {
    const value = Number(localStorage.getItem(PAGE_SIZE_KEY));
    return PAGE_SIZES.includes(value) ? value : 20;
  } catch {
    return 20;
  }
}

function savePageSize(value) {
  try {
    localStorage.setItem(PAGE_SIZE_KEY, String(value));
  } catch {}
}
const SKIP_CONFIRM_KEY = "nibchat.kb.skipDeleteConfirm";

function loadSkipConfirm() {
  try {
    return localStorage.getItem(SKIP_CONFIRM_KEY) === "1";
  } catch {
    return false;
  }
}

function saveSkipConfirm(value) {
  try {
    localStorage.setItem(SKIP_CONFIRM_KEY, value ? "1" : "0");
  } catch {}
}

function formatBytes(value) {
  const number = Number(value) || 0;
  if (number <= 0) return "0 B";
  return formatFileSize(number) || "0 B";
}

function formatPercent(value) {
  const number = Number(value) || 0;
  return `${number >= 10 ? number.toFixed(0) : number.toFixed(1)}%`;
}

function formatDate(iso) {
  if (!iso) return "";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  const pad = (n) => String(n).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}

const STAGE_LABELS = {
  queued: "排队中",
  embedding: "向量化",
  storing: "写入知识库",
  done: "已完成",
  failed: "失败",
};

function jobStatusLabel(job) {
  if (!job) return "";
  if (job.status === "failed") return job.error ? `失败：${job.error}` : "失败";
  if (job.status === "done") return "已完成";
  const stage = STAGE_LABELS[job.stage] || (job.status === "pending" ? "排队中" : "处理中");
  if (job.totalChunks > 0) {
    return `${stage} ${job.embeddedChunks}/${job.totalChunks}`;
  }
  return stage;
}

export class KnowledgeView extends PanelView {
  #listEl;
  #emptyEl;
  #countEl;
  #searchEl;
  #statsEl;
  #barEl;
  #errorEl;
  #noteEl;
  #jobsEl;
  #jobsToggle;
  #uploadInput;
  #newButton;
  #detail;
  #editor;
  #pager;
  #selectAll;
  #selectedCount;
  #deleteSelected;
  #clearSelection;
  #skipConfirm;

  #documents = [];
  #selected = new Set();
  #query = "";
  #busy = false;
  #jobsOpen = false;
  #page = 1;
  #pageSize = loadPageSize();
  #skipDeleteConfirm = loadSkipConfirm();
  #modal = null;
  #modalFinish = null;

  constructor(options) {
    super(options);
    const el = this.element;
    this.#listEl = el.querySelector("#kb-list");
    this.#emptyEl = el.querySelector("#kb-empty");
    this.#countEl = el.querySelector("#kb-count");
    this.#searchEl = el.querySelector("#kb-search");
    this.#statsEl = el.querySelector("#kb-stats");
    this.#barEl = el.querySelector("#kb-bar");
    this.#errorEl = el.querySelector("#kb-error");
    this.#noteEl = el.querySelector("#kb-note");
    this.#jobsEl = el.querySelector("#kb-jobs");
    this.#jobsToggle = el.querySelector("#kb-jobs-toggle");
    this.#uploadInput = el.querySelector("#kb-upload");
    this.#newButton = el.querySelector("#kb-new");
    this.#detail = el.querySelector("#kb-detail");
    this.#editor = el.querySelector("#kb-editor");
    this.#pager = el.querySelector("#kb-pager");
    this.#selectAll = el.querySelector("#kb-select-all");
    this.#selectedCount = el.querySelector("#kb-selected-count");
    this.#deleteSelected = el.querySelector("#kb-delete-selected");
    this.#clearSelection = el.querySelector("#kb-clear-selection");
    this.#skipConfirm = el.querySelector("#kb-skip-confirm");

    el.querySelector("#kb-back").addEventListener("click", () => this.manager.close(this));
    el.querySelector("#kb-refresh").addEventListener("click", () => void this.refresh());
    this.#newButton.addEventListener("click", () => this.#openEditor(null));
    el.querySelector("#kb-upload-button").addEventListener("click", () => this.#uploadInput.click());
    this.#uploadInput.addEventListener("change", () => void this.#handleUpload());
    this.#jobsToggle.addEventListener("click", () => void this.#toggleJobs());
    this.#selectAll.addEventListener("change", () => this.#toggleSelectAll());
    this.#deleteSelected.addEventListener("click", () => void this.#removeSelected());
    this.#clearSelection.addEventListener("click", () => this.#clearSelectionState());
    this.#skipConfirm.addEventListener("change", () => {
      this.#skipDeleteConfirm = this.#skipConfirm.checked;
      saveSkipConfirm(this.#skipDeleteConfirm);
    });
    this.#searchEl.addEventListener("input", () => {
      this.#query = this.#searchEl.value.trim();
      this.#page = 1;
      this.#renderDocuments();
    });
    this.#searchEl.addEventListener("keydown", (event) => {
      if (event.key !== "Escape" || !this.#searchEl.value) return;
      event.preventDefault();
      event.stopPropagation();
      this.#searchEl.value = "";
      this.#query = "";
      this.#page = 1;
      this.#renderDocuments();
    });
  }

  activate() {
    super.activate();
    void this.refresh();
  }

  #setError(text) {
    this.#errorEl.hidden = !text;
    this.#errorEl.textContent = text || "";
  }

  #setNote(text) {
    this.#noteEl.hidden = !text;
    this.#noteEl.textContent = text || "";
  }

  #setBusy(value) {
    this.#busy = value;
    const buttons = this.element.querySelectorAll(".kb-toolbar button");
    for (const button of buttons) {
      if (button.id === "kb-jobs-toggle") continue;
      button.disabled = value;
    }
    this.#syncSelectionUi();
  }

  async refresh() {
    if (this.#busy) return;
    this.#setError("");
    this.#setBusy(true);
    try {
      const [documents, stats] = await Promise.all([
        invoke("rag_list_documents"),
        invoke("rag_stats"),
      ]);
      this.#documents = documents ?? [];
      const ids = new Set(this.#documents.map((doc) => doc.id));
      for (const id of [...this.#selected]) {
        if (!ids.has(id)) this.#selected.delete(id);
      }
      this.#renderStats(stats);
      this.#renderDocuments();
      this.#syncSelectionUi();
    } catch (error) {
      this.#documents = [];
      this.#renderDocuments();
      this.#syncSelectionUi();
      this.#setError(String(error));
    } finally {
      this.#setBusy(false);
    }
  }

  #renderStats(stats) {
    if (!stats) {
      this.#statsEl.textContent = "";
      this.#barEl.style.width = "0%";
      return;
    }
    const percent = Number(stats.usedPercent) || 0;
    this.#statsEl.textContent =
      `文档 ${stats.documentCount} 篇 · 分块 ${stats.chunkCount} 个 · 已用 ${formatBytes(stats.usedBytes)} / ${formatBytes(stats.limitBytes)}（${formatPercent(percent)}）`;
    this.#barEl.style.width = `${Math.min(100, Math.max(0, percent))}%`;
    this.#barEl.classList.toggle("is-warn", percent >= 90);
  }

  #visibleDocuments() {
    const keyword = this.#query.toLowerCase();
    const filtered = keyword
      ? this.#documents.filter(
          (doc) =>
            (doc.title || "").toLowerCase().includes(keyword) ||
            String(doc.id).includes(keyword),
        )
      : this.#documents;
    return filtered;
  }

  #renderDocuments() {
    const filtered = this.#visibleDocuments();
    const total = this.#documents.length;
    if (this.#query) {
      this.#countEl.textContent = `筛选 ${filtered.length} / ${total}`;
    } else {
      this.#countEl.textContent = total ? `共 ${total} 篇` : "";
    }
    this.#listEl.replaceChildren();
    if (!filtered.length) {
      this.#emptyEl.hidden = false;
      this.#emptyEl.textContent = total
        ? "没有匹配的文档"
        : "知识库还是空的。可以新建文档、上传文件，或让 Agent 用 rag_create_document 写入。";
      this.#renderPager(0, 0);
      this.#syncSelectionUi();
      return;
    }
    this.#emptyEl.hidden = true;
    const size = this.#pageSize;
    const pages = Math.max(1, Math.ceil(filtered.length / size));
    if (this.#page > pages) this.#page = pages;
    if (this.#page < 1) this.#page = 1;
    const start = (this.#page - 1) * size;
    const shown = filtered.slice(start, start + size);
    for (const doc of shown) {
      this.#listEl.append(this.#buildRow(doc));
    }
    this.#renderPager(this.#page, pages, filtered.length);
    this.#syncSelectionUi();
  }

  #renderPager(page, pages, total = 0) {
    const box = this.#pager;
    if (!box) return;
    box.replaceChildren();
    if (pages <= 1) {
      box.hidden = true;
      return;
    }
    box.hidden = false;

    const info = document.createElement("span");
    info.className = "kb-pager-info";
    info.textContent = `第 ${page} / ${pages} 页 · 共 ${total} 篇`;

    const sizeLabel = document.createElement("label");
    sizeLabel.className = "kb-pager-size";
    const sizeText = document.createElement("span");
    sizeText.textContent = "每页";
    const sizeSelect = document.createElement("select");
    sizeSelect.setAttribute("aria-label", "每页条数");
    for (const size of PAGE_SIZES) {
      const option = document.createElement("option");
      option.value = String(size);
      option.textContent = `${size} 条`;
      option.selected = size === this.#pageSize;
      sizeSelect.append(option);
    }
    sizeSelect.addEventListener("change", () => {
      const next = Number(sizeSelect.value) || 20;
      this.#pageSize = next;
      savePageSize(next);
      this.#page = 1;
      this.#renderDocuments();
    });
    sizeLabel.append(sizeText, sizeSelect);

    const prev = document.createElement("button");
    prev.type = "button";
    prev.className = "plain-button";
    prev.textContent = "上一页";
    prev.disabled = page <= 1;
    prev.addEventListener("click", () => {
      if (this.#page <= 1) return;
      this.#page -= 1;
      this.#renderDocuments();
      this.#listEl.scrollIntoView({ block: "nearest" });
    });

    const next = document.createElement("button");
    next.type = "button";
    next.className = "plain-button";
    next.textContent = "下一页";
    next.disabled = page >= pages;
    next.addEventListener("click", () => {
      if (this.#page >= pages) return;
      this.#page += 1;
      this.#renderDocuments();
      this.#listEl.scrollIntoView({ block: "nearest" });
    });

    box.append(prev, info, next, sizeLabel);
  }

  #syncSelectionUi() {
    const visible = this.#visibleDocuments();
    const visibleIds = visible.map((doc) => doc.id);
    const selectedVisible = visibleIds.filter((id) => this.#selected.has(id)).length;
    if (this.#selectAll) {
      this.#selectAll.checked = visibleIds.length > 0 && selectedVisible === visibleIds.length;
      this.#selectAll.indeterminate = selectedVisible > 0 && selectedVisible < visibleIds.length;
      this.#selectAll.disabled = visibleIds.length === 0 || this.#busy;
    }
    if (this.#selectedCount) {
      this.#selectedCount.textContent = `已选 ${this.#selected.size} 篇`;
    }
    if (this.#deleteSelected) {
      this.#deleteSelected.disabled = this.#selected.size === 0 || this.#busy;
    }
    if (this.#clearSelection) {
      this.#clearSelection.hidden = this.#selected.size === 0;
    }
    if (this.#skipConfirm) {
      this.#skipConfirm.checked = this.#skipDeleteConfirm;
    }
    for (const row of this.#listEl.querySelectorAll(".kb-row")) {
      const id = Number(row.dataset.id);
      const box = row.querySelector(".kb-check");
      if (box) box.checked = this.#selected.has(id);
      row.classList.toggle("is-selected", this.#selected.has(id));
    }
  }

  #toggleSelectAll() {
    const ids = this.#visibleDocuments().map((doc) => doc.id);
    if (this.#selectAll.checked) {
      for (const id of ids) this.#selected.add(id);
    } else {
      for (const id of ids) this.#selected.delete(id);
    }
    this.#syncSelectionUi();
  }

  #clearSelectionState() {
    this.#selected.clear();
    this.#syncSelectionUi();
  }

  #buildRow(doc) {
    const row = document.createElement("div");
    row.className = "kb-row";
    row.dataset.id = String(doc.id);

    const check = document.createElement("input");
    check.type = "checkbox";
    check.className = "kb-check";
    check.checked = this.#selected.has(doc.id);
    check.setAttribute("aria-label", `选择 ${doc.title || `文档 ${doc.id}`}`);
    check.addEventListener("change", () => {
      if (check.checked) this.#selected.add(doc.id);
      else this.#selected.delete(doc.id);
      this.#syncSelectionUi();
    });

    const copy = document.createElement("div");
    copy.className = "kb-row-copy";
    const title = document.createElement("strong");
    title.textContent = doc.title || `（未命名文档 ${doc.id}）`;
    const meta = document.createElement("span");
    meta.textContent = `${doc.chunkCount} 块 · ${formatDate(doc.createdAt)}`;
    copy.append(title, meta);

    const actions = document.createElement("div");
    actions.className = "kb-row-actions";

    const view = document.createElement("button");
    view.type = "button";
    view.className = "plain-button";
    view.textContent = "查看";
    view.addEventListener("click", () => void this.#openDetail(doc.id));

    const edit = document.createElement("button");
    edit.type = "button";
    edit.className = "plain-button";
    edit.textContent = "编辑";
    edit.addEventListener("click", () => void this.#openEditor(doc));

    const remove = document.createElement("button");
    remove.type = "button";
    remove.className = "plain-button kb-danger";
    remove.textContent = "删除";
    remove.addEventListener("click", () => void this.#remove(doc));

    actions.append(view, edit, remove);
    row.append(check, copy, actions);
    return row;
  }

  #closeDetail() {
    this.#detail.hidden = true;
    this.#detail.replaceChildren();
  }

  handleEscape() {
    if (this.#modal) {
      this.#modalFinish?.({ ok: false, skip: false });
      return true;
    }
    if (!this.#detail.hidden) {
      this.#closeDetail();
      return true;
    }
    if (!this.#editor.hidden) {
      this.#closeEditor();
      return true;
    }
    return super.handleEscape();
  }

  async #openDetail(id) {
    this.#closeDetail();
    this.#editor.hidden = true;
    this.#detail.hidden = false;
    const loading = document.createElement("p");
    loading.className = "kb-detail-loading";
    loading.textContent = "正在读取文档…";
    this.#detail.append(loading);
    try {
      const [doc, chunks] = await Promise.all([
        invoke("rag_document_detail", { id }),
        invoke("rag_document_chunks", { id }),
      ]);
      this.#renderDetail(id, doc, chunks ?? []);
    } catch (error) {
      loading.textContent = `读取失败：${error}`;
    }
  }

  #renderDetail(id, doc, chunks) {
    this.#detail.replaceChildren();
    const head = document.createElement("div");
    head.className = "kb-detail-head";
    const title = document.createElement("strong");
    title.textContent = doc.title || `（未命名文档 ${id}）`;
    const close = document.createElement("button");
    close.type = "button";
    close.className = "plain-button";
    close.textContent = "关闭";
    close.addEventListener("click", () => this.#closeDetail());
    head.append(title, close);

    const tabs = document.createElement("div");
    tabs.className = "kb-detail-tabs";
    const contentPane = document.createElement("pre");
    contentPane.className = "kb-detail-content";
    contentPane.textContent = doc.content || "（没有原文）";
    const chunksPane = document.createElement("div");
    chunksPane.className = "kb-chunk-list";
    for (const chunk of chunks) {
      const item = document.createElement("div");
      item.className = "kb-chunk";
      const label = document.createElement("span");
      label.className = "kb-chunk-label";
      label.textContent = `#${chunk.chunkIndex + 1} · ${chunk.content.length} 字`;
      const text = document.createElement("p");
      text.textContent = chunk.content;
      item.append(label, text);
      chunksPane.append(item);
    }
    if (!chunks.length) {
      const empty = document.createElement("p");
      empty.className = "kb-detail-loading";
      empty.textContent = "这篇文档还没有分块";
      chunksPane.append(empty);
    }

    const showContent = document.createElement("button");
    showContent.type = "button";
    showContent.className = "kb-detail-tab is-active";
    showContent.textContent = `原文（${doc.content.length} 字）`;
    const showChunks = document.createElement("button");
    showChunks.type = "button";
    showChunks.className = "kb-detail-tab";
    showChunks.textContent = `分块（${chunks.length}）`;
    const setTab = (chunksActive) => {
      showContent.classList.toggle("is-active", !chunksActive);
      showChunks.classList.toggle("is-active", chunksActive);
      contentPane.hidden = chunksActive;
      chunksPane.hidden = !chunksActive;
    };
    showContent.addEventListener("click", () => setTab(false));
    showChunks.addEventListener("click", () => setTab(true));
    tabs.append(showContent, showChunks);
    setTab(true);

    this.#detail.append(head, tabs, contentPane, chunksPane);
  }

  #closeEditor() {
    this.#editor.hidden = true;
    this.#editor.replaceChildren();
  }

  async #openEditor(doc) {
    this.#closeDetail();
    this.#closeEditor();
    this.#editor.hidden = false;
    let current = null;
    if (doc?.id) {
      try {
        current = await invoke("rag_document_detail", { id: doc.id });
      } catch (error) {
        this.#setError(String(error));
        return;
      }
    }
    this.#editor.replaceChildren();

    const head = document.createElement("div");
    head.className = "kb-detail-head";
    const title = document.createElement("strong");
    title.textContent = current ? `编辑文档 #${current.id}` : "新建文档";
    const close = document.createElement("button");
    close.type = "button";
    close.className = "plain-button";
    close.textContent = "关闭";
    close.addEventListener("click", () => this.#closeEditor());
    head.append(title, close);

    const titleField = document.createElement("div");
    titleField.className = "setting-field";
    const titleLabel = document.createElement("label");
    titleLabel.textContent = "标题";
    const titleInput = document.createElement("input");
    titleInput.type = "text";
    titleInput.maxLength = 200;
    titleInput.spellcheck = false;
    titleInput.placeholder = "最多 200 字，可留空";
    titleInput.value = current?.title ?? "";
    titleField.append(titleLabel, titleInput);

    const contentField = document.createElement("div");
    contentField.className = "setting-field";
    const contentLabel = document.createElement("label");
    contentLabel.textContent = "正文（纯文本）";
    const contentInput = document.createElement("textarea");
    contentInput.className = "kb-editor-textarea";
    contentInput.spellcheck = false;
    contentInput.placeholder = "粘贴或输入纯文本，最多 2MB、切片数不超过 500";
    contentInput.value = current?.content ?? "";
    contentField.append(contentLabel, contentInput);

    const previewBox = document.createElement("div");
    previewBox.className = "kb-preview";
    previewBox.hidden = true;

    const actions = document.createElement("div");
    actions.className = "model-actions";
    const preview = document.createElement("button");
    preview.type = "button";
    preview.className = "plain-button";
    preview.textContent = "预览分块";
    const save = document.createElement("button");
    save.type = "button";
    save.className = "primary-button";
    save.textContent = current ? "保存更新" : "提交创建";
    actions.append(preview, save);

    const status = document.createElement("p");
    status.className = "settings-note";
    status.hidden = true;

    const setStatus = (text, tone = "ok") => {
      status.hidden = !text;
      status.textContent = text || "";
      status.className = `settings-note${tone === "ok" ? " is-ok" : " is-error"}`;
    };

    preview.addEventListener("click", async () => {
      const content = contentInput.value;
      if (!content.trim()) {
        setStatus("先填正文再预览", "error");
        return;
      }
      preview.disabled = true;
      setStatus("正在切片…", "ok");
      try {
        const result = await invoke("rag_preview_chunks", { content });
        previewBox.replaceChildren();
        previewBox.hidden = false;
        const headLine = document.createElement("p");
        headLine.className = "kb-preview-head";
        headLine.textContent = `共 ${result.count} 块（size=${result.size}，overlap=${result.overlap}）`;
        previewBox.append(headLine);
        for (const chunk of result.chunks ?? []) {
          const item = document.createElement("div");
          item.className = "kb-chunk";
          const label = document.createElement("span");
          label.className = "kb-chunk-label";
          label.textContent = `#${chunk.index + 1} · ${chunk.char_length} 字`;
          const text = document.createElement("p");
          text.textContent = chunk.content;
          item.append(label, text);
          previewBox.append(item);
        }
        setStatus("", "ok");
      } catch (error) {
        setStatus(String(error), "error");
      } finally {
        preview.disabled = false;
      }
    });

    save.addEventListener("click", async () => {
      const content = contentInput.value;
      if (!content.trim()) {
        setStatus("正文不能为空", "error");
        contentInput.focus();
        return;
      }
      save.disabled = true;
      preview.disabled = true;
      setStatus(current ? "正在提交更新…" : "正在提交创建…", "ok");
      try {
        const result = current
          ? await invoke("rag_update_document", {
              id: current.id,
              title: titleInput.value.trim(),
              content,
            })
          : await invoke("rag_create_document", {
              title: titleInput.value.trim(),
              content,
            });
        const job = await this.#waitJobWithProgress(result.job.id, (current) => {
          setStatus(`任务 #${result.job.id}：${jobStatusLabel(current)}…`, "ok");
        });
        if (!job) {
          setStatus("读取任务进度失败，请稍后在「任务记录」里查看", "error");
          return;
        }
        if (job.status === "failed") {
          setStatus(`任务失败：${job.error || "未知错误"}`, "error");
          return;
        }
        this.#closeEditor();
        this.#setNote(
          job?.status === "done"
            ? `已保存（任务 #${result.job.id} 完成）`
            : `已提交（任务 #${result.job.id} 处理中，稍后刷新查看）`,
        );
        this.#setError("");
        await this.refresh();
      } catch (error) {
        setStatus(String(error), "error");
      } finally {
        save.disabled = false;
        preview.disabled = false;
      }
    });

    this.#editor.append(head, titleField, contentField, previewBox, actions, status);
    titleInput.focus();
  }

  #confirm({ title, message, withSkip = false }) {
    return new Promise((resolve) => {
      const backdrop = document.createElement("div");
      backdrop.className = "kb-modal-backdrop";
      const card = document.createElement("div");
      card.className = "kb-modal-card";
      card.setAttribute("role", "dialog");
      card.setAttribute("aria-modal", "true");
      card.setAttribute("aria-label", title);

      const heading = document.createElement("strong");
      heading.textContent = title;
      const body = document.createElement("p");
      body.textContent = message;
      card.append(heading, body);

      let skipBox = null;
      if (withSkip) {
        const label = document.createElement("label");
        label.className = "kb-check-label kb-modal-skip";
        skipBox = document.createElement("input");
        skipBox.type = "checkbox";
        skipBox.checked = this.#skipDeleteConfirm;
        label.append(skipBox, document.createTextNode("以后单条删除不再确认"));
        card.append(label);
      }

      const actions = document.createElement("div");
      actions.className = "kb-modal-actions";
      const cancel = document.createElement("button");
      cancel.type = "button";
      cancel.className = "plain-button";
      cancel.textContent = "取消";
      const confirm = document.createElement("button");
      confirm.type = "button";
      confirm.className = "primary-button kb-modal-danger";
      confirm.textContent = "删除";
      actions.append(cancel, confirm);
      card.append(actions);
      backdrop.append(card);
      document.body.append(backdrop);

      const finish = (value) => {
        if (this.#modal !== backdrop) return;
        backdrop.remove();
        this.#modal = null;
        this.#modalFinish = null;
        resolve(value);
      };
      this.#modal = backdrop;
      this.#modalFinish = finish;
      cancel.addEventListener("click", () => finish({ ok: false, skip: false }));
      confirm.addEventListener("click", () =>
        finish({ ok: true, skip: Boolean(skipBox?.checked) }),
      );
      backdrop.addEventListener("click", (event) => {
        if (event.target === backdrop) finish({ ok: false, skip: false });
      });
      cancel.focus();
    });
  }

  async #remove(doc) {
    const label = doc.title || `文档 ${doc.id}`;
    if (!this.#skipDeleteConfirm) {
      const result = await this.#confirm({
        title: "删除知识库文档？",
        message: `「${label}」和全部分块会一起删除，不可恢复。`,
        withSkip: true,
      });
      if (!result.ok) return;
      if (result.skip) {
        this.#skipDeleteConfirm = true;
        saveSkipConfirm(true);
        this.#syncSelectionUi();
      }
    }
    try {
      await invoke("rag_delete_document", { id: doc.id });
      this.#selected.delete(doc.id);
      this.#setNote(`已删除「${label}」`);
      this.#setError("");
      this.#closeDetail();
      await this.refresh();
    } catch (error) {
      this.#setError(String(error));
    }
  }

  async #removeSelected() {
    const ids = [...this.#selected];
    if (!ids.length || this.#busy) return;
    const result = await this.#confirm({
      title: `删除 ${ids.length} 篇文档？`,
      message: "选中的文档和全部分块会一起删除，不可恢复。",
    });
    if (!result.ok) return;
    this.#setBusy(true);
    this.#setError("");
    this.#setNote("");
    const errors = [];
    let removed = 0;
    let index = 0;
    for (const id of ids) {
      index += 1;
      this.#setNote(`正在删除 ${index} / ${ids.length}…`);
      try {
        await invoke("rag_delete_document", { id });
        this.#selected.delete(id);
        removed += 1;
      } catch (error) {
        errors.push(`#${id}：${error}`);
      }
    }
    this.#setBusy(false);
    if (removed) this.#setNote(`已删除 ${removed} 篇文档`);
    if (errors.length) this.#setError(errors.join("；"));
    this.#closeDetail();
    await this.refresh();
  }

  async #waitJobWithProgress(jobId, onProgress) {
    const deadline = Date.now() + 120000;
    let last = null;
    while (Date.now() < deadline) {
      try {
        last = await invoke("rag_job", { id: jobId });
      } catch (error) {
        return null;
      }
      if (last.status === "done" || last.status === "failed") return last;
      onProgress?.(last);
      await new Promise((resolve) => window.setTimeout(resolve, 700));
    }
    return last;
  }

  async #handleUpload() {
    const files = [...(this.#uploadInput.files ?? [])];
    this.#uploadInput.value = "";
    if (!files.length) return;
    this.#setError("");
    this.#setNote("");
    let okCount = 0;
    const errors = [];
    for (const file of files) {
      if (file.size > 2 * 1024 * 1024) {
        errors.push(`${file.name} 超过 2MB`);
        continue;
      }
      this.#setNote(`正在上传 ${file.name}…`);
      try {
        const data = await this.#fileToBase64(file);
        const result = await invoke("rag_import_document", { name: file.name, data });
        const job = await this.#waitJobWithProgress(result.job.id, (current) => {
          this.#setNote(`正在上传 ${file.name}：${jobStatusLabel(current)}…`);
        });
        if (job?.status === "failed") {
          errors.push(`${file.name}：${job.error || "处理失败"}`);
          continue;
        }
        okCount += 1;
      } catch (error) {
        errors.push(`${file.name}：${error}`);
      }
    }
    if (okCount) this.#setNote(`已上传 ${okCount} 个文件`);
    if (errors.length) this.#setError(errors.join("；"));
    await this.refresh();
  }

  async #fileToBase64(file) {
    const buffer = await file.arrayBuffer();
    const bytes = new Uint8Array(buffer);
    let binary = "";
    const chunk = 0x8000;
    for (let i = 0; i < bytes.length; i += chunk) {
      binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
    }
    return btoa(binary);
  }

  async #toggleJobs() {
    this.#jobsOpen = !this.#jobsOpen;
    this.#jobsToggle.setAttribute("aria-expanded", String(this.#jobsOpen));
    if (!this.#jobsOpen) {
      this.#jobsEl.hidden = true;
      this.#jobsEl.replaceChildren();
      return;
    }
    this.#jobsEl.hidden = false;
    this.#jobsEl.replaceChildren();
    const loading = document.createElement("p");
    loading.className = "kb-detail-loading";
    loading.textContent = "正在读取任务…";
    this.#jobsEl.append(loading);
    try {
      const jobs = (await invoke("rag_jobs", { limit: 20 })) ?? [];
      this.#jobsEl.replaceChildren();
      if (!jobs.length) {
        loading.textContent = "还没有异步任务";
        this.#jobsEl.append(loading);
        return;
      }
      for (const job of jobs) {
        const row = document.createElement("div");
        row.className = "kb-job";
        const kind = document.createElement("span");
        kind.className = "memory-item-kind";
        kind.textContent = job.type === "update" ? "更新" : "创建";
        const text = document.createElement("span");
        text.className = "kb-job-text";
        text.textContent = `《${job.title || "未命名"}》`;
        const state = document.createElement("span");
        state.className = "kb-job-state";
        state.classList.toggle("is-failed", job.status === "failed");
        state.classList.toggle("is-done", job.status === "done");
        state.textContent = jobStatusLabel(job);
        row.append(kind, text, state);
        this.#jobsEl.append(row);
      }
    } catch (error) {
      this.#jobsEl.replaceChildren();
      loading.textContent = `读取失败：${error}`;
      this.#jobsEl.append(loading);
    }
  }
}

export function knowledgeViewHtml() {
  return `
    <section class="settings-view kb-view" id="knowledge-view" aria-label="NibChat 知识库" tabindex="-1" hidden>
      <div class="settings-page">
        <header class="settings-header">
          <button class="icon-button" id="kb-back" type="button" aria-label="返回设置" title="返回设置">${icon("back")}</button>
          <h1>知识库</h1>
          <button class="icon-button kb-header-action" id="kb-refresh" type="button" aria-label="刷新" title="刷新">↻</button>
        </header>

        <div class="kb-stats-card">
          <div class="kb-stats-head">
            <span class="kb-stats" id="kb-stats">读取中…</span>
            <span class="field-hint" id="kb-count"></span>
          </div>
          <div class="kb-bar"><div class="kb-bar-fill" id="kb-bar"></div></div>
        </div>

        <div class="kb-toolbar">
          <input type="search" id="kb-search" class="history-search-input" placeholder="搜索标题或 ID…" autocomplete="off" spellcheck="false" aria-label="搜索文档" />
          <button class="plain-button" id="kb-new" type="button">新建文档</button>
          <button class="plain-button" id="kb-upload-button" type="button">上传文件</button>
          <input type="file" id="kb-upload" multiple hidden />
          <button class="plain-button" id="kb-jobs-toggle" type="button" aria-expanded="false">任务记录</button>
        </div>

        <div class="kb-selection">
          <label class="kb-check-label"><input type="checkbox" id="kb-select-all" /> 全选</label>
          <span class="kb-selected-count" id="kb-selected-count">已选 0 篇</span>
          <button class="plain-button kb-danger" id="kb-delete-selected" type="button" disabled>删除选中</button>
          <button class="plain-button" id="kb-clear-selection" type="button" hidden>取消选择</button>
          <label class="kb-check-label kb-skip-confirm" title="勾选后，单条删除直接执行，不再弹确认"><input type="checkbox" id="kb-skip-confirm" /> 单条删除不再确认</label>
        </div>

        <p class="settings-error" id="kb-error" role="status" hidden></p>
        <p class="settings-note" id="kb-note" role="status" hidden></p>

        <div class="kb-editor" id="kb-editor" hidden></div>
        <div class="kb-detail" id="kb-detail" hidden></div>

        <div class="kb-list" id="kb-list" role="list"></div>
        <div class="kb-pager" id="kb-pager" hidden></div>
        <p class="history-hint" id="kb-empty" hidden></p>
        <div class="kb-jobs" id="kb-jobs" hidden></div>
      </div>
    </section>
  `;
}
