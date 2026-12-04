import { PanelView } from "../app/views";
import { invoke } from "@tauri-apps/api/core";

/// 历史条目上的时间：今天只显示时分，更早的带上日期。
function formatTime(ms) {
  if (!ms) return "";
  const date = new Date(ms);
  const pad = (value) => String(value).padStart(2, "0");
  const clock = `${pad(date.getHours())}:${pad(date.getMinutes())}`;
  if (date.toDateString() === new Date().toDateString()) return clock;
  return `${date.getMonth() + 1}/${date.getDate()} ${clock}`;
}

/// 翻译历史是独立的一页，和翻译页平级——不是塞在翻译页里的一块。
export class TranslateHistoryView extends PanelView {
  #list;
  #empty;
  #onPick = null;

  constructor(options) {
    super(options);
    this.#list = this.element.querySelector("#translate-history-list");
    this.#empty = this.element.querySelector("#translate-history-empty");
    this.element
      .querySelector("#translate-history-back")
      .addEventListener("click", () => this.manager.close(this));
  }

  /// 由翻译页提供：点一条记录后把内容填回去。
  onPick(handler) {
    this.#onPick = handler;
  }

  activate() {
    super.activate();
    void this.refresh();
  }

  async refresh() {
    this.#list.replaceChildren();
    this.#empty.hidden = true;
    let rows = [];
    try {
      rows = (await invoke("list_translations", { limit: 200 })) ?? [];
    } catch (error) {
      this.#empty.hidden = false;
      this.#empty.textContent = `读取失败：${error}`;
      return;
    }

    if (!rows.length) {
      this.#empty.hidden = false;
      this.#empty.textContent = "还没有翻译记录。";
      return;
    }

    for (const row of rows) {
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
      meta.textContent = row.engine || "";

      item.append(head, output, meta);
      item.addEventListener("click", () => {
        this.#onPick?.(row);
        this.manager.close(this);
      });
      this.#list.append(item);
    }
  }
}

export function initTranslateHistory(manager) {
  return new TranslateHistoryView({
    name: "translateHistory",
    manager,
    element: document.querySelector("#translate-history-view"),
    toggleButton: null,
    initialFocus: document.querySelector("#translate-history-list"),
  });
}
