import { PanelView } from "../app/views";
import { invoke } from "@tauri-apps/api/core";
import { formatTime } from "../ui/format";

/// 翻译历史是独立的一页，和翻译页平级——不是塞在翻译页里的一块。
export class TranslateHistoryView extends PanelView {
  #list;
  #empty;
  #search;
  #count;
  #onPick = null;
  /// 从哪一页进来的：返回时回到它，而不是直接落回对话页。
  #returnTo = null;

  /// 全量记录缓存。搜索在前端过滤——上限 200 条，逐条比对原文和译文
  /// 比来回打一次 IPC 快，输入时也不会有延迟。
  #rows = [];

  constructor(options) {
    super(options);
    this.#list = this.element.querySelector("#translate-history-list");
    this.#empty = this.element.querySelector("#translate-history-empty");
    this.#search = this.element.querySelector("#translate-history-search");
    this.#count = this.element.querySelector("#translate-history-count");

    this.element.querySelector("#translate-history-back").addEventListener("click", () => {
      const back = this.#returnTo;
      if (back) this.manager.open(back);
      else this.manager.close(this);
    });

    this.#search.addEventListener("input", () => this.#render());
    // Esc 先清空搜索，再按一次才关页面。
    this.#search.addEventListener("keydown", (event) => {
      if (event.key !== "Escape") return;
      if (!this.#search.value) return;
      event.preventDefault();
      event.stopPropagation();
      this.#search.value = "";
      this.#render();
    });
  }

  /// 由翻译页提供：点一条记录后把内容填回去。
  onPick(handler) {
    this.#onPick = handler;
  }

  /// 由 main.js 指定返回目标，让「返回」回到翻译页而不是对话页。
  returnTo(view) {
    this.#returnTo = view;
  }

  activate() {
    super.activate();
    void this.refresh();
  }

  /// 每次进来都清空搜索，避免上次的筛选把新记录挡掉。
  async refresh() {
    this.#search.value = "";
    this.#list.replaceChildren();
    this.#empty.hidden = true;
    this.#count.textContent = "";
    this.#rows = [];

    try {
      this.#rows = (await invoke("list_translations", { limit: 200 })) ?? [];
    } catch (error) {
      this.#empty.hidden = false;
      this.#empty.textContent = `读取失败：${error}`;
      return;
    }

    this.#render();
  }

  #keywords() {
    return this.#search.value.trim().toLowerCase().split(/\s+/).filter(Boolean);
  }

  #render() {
    const keywords = this.#keywords();
    const matched = keywords.length
      ? this.#rows.filter((row) => {
          // 原文、译文、备选译法和说明都参与匹配，用多个关键词时要求全部命中。
          const haystack = [
            row.input ?? "",
            row.output ?? "",
            ...(row.alternatives ?? []),
            row.notes ?? "",
          ]
            .join("\n")
            .toLowerCase();
          return keywords.every((word) => haystack.includes(word));
        })
      : this.#rows;

    this.#list.replaceChildren();
    this.#count.textContent = keywords.length
      ? `${matched.length} / ${this.#rows.length}`
      : this.#rows.length
        ? `${this.#rows.length} 条`
        : "";

    if (!this.#rows.length) {
      this.#empty.hidden = false;
      this.#empty.textContent = "还没有翻译记录。";
      return;
    }
    if (!matched.length) {
      this.#empty.hidden = false;
      this.#empty.textContent = `没有匹配「${this.#search.value.trim()}」的记录。`;
      return;
    }
    this.#empty.hidden = true;

    for (const row of matched) {
      const item = document.createElement("button");
      item.type = "button";
      item.className = "history-row";

      const head = document.createElement("div");
      head.className = "history-row-head";
      const input = document.createElement("strong");
      input.className = "history-row-input";
      input.textContent = row.input || `（${row.imageCount} 张图片）`;
      const time = document.createElement("time");
      time.className = "history-row-time";
      time.textContent = formatTime(row.createdAt);
      head.append(input, time);

      const output = document.createElement("p");
      output.className = "history-row-output";
      output.textContent = row.output;

      const meta = document.createElement("span");
      meta.className = "history-row-meta";
      const parts = [row.engine || ""];
      if (row.alternatives?.length) parts.push(`备选 ${row.alternatives.length} 条`);
      if (row.notes) parts.push("含说明");
      meta.textContent = parts.filter(Boolean).join(" · ");

      item.append(head, output, meta);
      if (keywords.length) this.#highlight(item, keywords);
      item.addEventListener("click", () => {
        this.#onPick?.(row);
        this.manager.close(this);
      });
      this.#list.append(item);
    }
  }

  /// 把命中的关键词包进 <mark>。走 TreeWalker 只碰文本节点，
  /// 不会破坏已经建好的结构，也不用把内容重新解析成 HTML。
  #highlight(root, keywords) {
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    const targets = [];
    while (walker.nextNode()) targets.push(walker.currentNode);

    for (const node of targets) {
      const text = node.nodeValue ?? "";
      const lower = text.toLowerCase();
      const hits = [];
      for (const word of keywords) {
        let from = 0;
        while (from <= lower.length) {
          const at = lower.indexOf(word, from);
          if (at < 0) break;
          hits.push([at, at + word.length]);
          from = at + word.length;
        }
      }
      if (!hits.length) continue;

      hits.sort((a, b) => a[0] - b[0]);
      const merged = [];
      for (const [start, end] of hits) {
        const last = merged[merged.length - 1];
        if (last && start <= last[1]) last[1] = Math.max(last[1], end);
        else merged.push([start, end]);
      }

      const fragment = document.createDocumentFragment();
      let cursor = 0;
      for (const [start, end] of merged) {
        if (start > cursor) fragment.append(text.slice(cursor, start));
        const mark = document.createElement("mark");
        mark.textContent = text.slice(start, end);
        fragment.append(mark);
        cursor = end;
      }
      if (cursor < text.length) fragment.append(text.slice(cursor));
      node.replaceWith(fragment);
    }
  }
}

export function initTranslateHistory(manager) {
  return new TranslateHistoryView({
    name: "translateHistory",
    manager,
    element: document.querySelector("#translate-history-view"),
    toggleButton: null,
    initialFocus: document.querySelector("#translate-history-search"),
  });
}
