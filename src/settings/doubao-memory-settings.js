import { invoke } from "@tauri-apps/api/core";

const VISIBLE_ROWS = 5;

function emptyText(text) {
  const empty = document.createElement("p");
  empty.className = "memory-empty";
  empty.textContent = text;
  return empty;
}

export function initDoubaoMemorySettings() {
  const view = document.querySelector("#settings-view");
  const hint = document.querySelector("#doubao-memory-hint");
  const switchWrap = document.querySelector("#doubao-memory-switch-wrap");
  const toggle = document.querySelector("#doubao-memory-switch");
  const toggleLabel = document.querySelector("#doubao-memory-switch-label");
  const count = document.querySelector("#doubao-memory-count");
  const refreshButton = document.querySelector("#doubao-memory-refresh");
  const clearButton = document.querySelector("#doubao-memory-clear");
  const list = document.querySelector("#doubao-memory-list");
  const errorLabel = document.querySelector("#doubao-memory-error");
  const noteLabel = document.querySelector("#doubao-memory-note");
  const trigger = document.querySelector("#doubao-memory-trigger");
  const panel = document.querySelector("#doubao-memory-panel");
  if (!view || !list) return { reload() {} };

  let state = null;
  let busy = false;
  let expanded = false;
  let open = false;
  let animating = false;

  function finishAfter(el, ms, cleanup) {
    let done = false;
    const run = () => {
      if (done) return;
      done = true;
      el.removeEventListener("transitionend", onEnd);
      clearTimeout(timer);
      cleanup();
    };
    const onEnd = (event) => {
      if (event.target !== el || event.propertyName !== "height") return;
      run();
    };
    el.addEventListener("transitionend", onEnd);
    const timer = setTimeout(run, ms + 80);
  }

  function togglePanel() {
    if (!panel || animating) return;
    animating = true;
    const next = !open;
    open = next;
    trigger.setAttribute("aria-expanded", String(next));
    trigger.classList.toggle("is-active", next);
    const fromHeight = panel.getBoundingClientRect().height;
    const fromMargin = parseFloat(getComputedStyle(panel).marginTop) || 0;
    panel.style.transition = "none";
    panel.style.height = `${fromHeight}px`;
    panel.style.marginTop = `${fromMargin}px`;
    panel.style.opacity = next ? "0" : "1";
    panel.removeAttribute("inert");
    void panel.offsetHeight;
    panel.style.transition = "";
    const targetMargin = 10;
    if (next) {
      panel.style.height = "auto";
      panel.style.marginTop = `${targetMargin}px`;
      const autoHeight = panel.getBoundingClientRect().height;
      const targetHeight = Math.max(0, autoHeight - targetMargin);
      panel.style.height = `${fromHeight}px`;
      panel.style.marginTop = `${fromMargin}px`;
      void panel.offsetHeight;
      panel.style.height = `${targetHeight}px`;
      panel.style.marginTop = `${targetMargin}px`;
      panel.style.opacity = "1";
    } else {
      panel.style.height = "0px";
      panel.style.marginTop = "0px";
      panel.style.opacity = "0";
    }
    finishAfter(panel, 200, () => {
      animating = false;
      if (open) {
        panel.style.height = "";
        panel.style.marginTop = "";
        panel.style.opacity = "";
      } else {
        panel.style.height = "";
        panel.style.marginTop = "";
        panel.style.opacity = "";
        panel.setAttribute("inert", "");
      }
    });
  }

  function setError(text) {
    errorLabel.hidden = !text;
    errorLabel.textContent = text || "";
  }

  function setNote(text, tone = "ok") {
    noteLabel.hidden = !text;
    noteLabel.textContent = text || "";
    noteLabel.className = `settings-note${tone ? ` is-${tone}` : ""}`;
  }

  function render() {
    list.replaceChildren();
    if (!state) {
      hint.textContent = busy ? "正在读取豆包账号里的记忆…" : "登录豆包后可查看账号里的记忆";
      toggle.checked = false;
      toggle.disabled = true;
      switchWrap.classList.remove("is-on");
      toggleLabel.textContent = "记忆开关";
      count.textContent = busy ? "读取中…" : "未读取";
      refreshButton.disabled = busy;
      clearButton.disabled = true;
      return;
    }

    if (!state.loggedIn) {
      hint.textContent = "登录豆包后可查看和管理账号里的记忆";
      toggle.checked = false;
      toggle.disabled = true;
      switchWrap.classList.remove("is-on");
      toggleLabel.textContent = "记忆开关";
      count.textContent = "未登录";
      refreshButton.disabled = busy;
      clearButton.disabled = true;
      list.append(emptyText("登录豆包后，这里会列出豆包账号里保存的记忆。"));
      return;
    }

    const memories = state.memories ?? [];
    const on = Boolean(state.switchOn);
    toggle.checked = on;
    toggle.disabled = busy || !state.available;
    switchWrap.classList.toggle("is-on", on);
    toggleLabel.textContent = state.available ? (on ? "已开启" : "已关闭") : "不可用";
    hint.textContent = on
      ? "豆包会自动记住你让它保存的长期信息"
      : "豆包记忆已关闭，已保存的内容仍可单独删除";
    const limit = Number(state.limit) > 0 ? ` / ${state.limit}` : "";
    count.textContent = `已保存 ${memories.length}${limit} 条`;
    refreshButton.disabled = busy;
    clearButton.disabled = busy || memories.length === 0;
    if (!memories.length) {
      list.append(emptyText(on ? "豆包还没有保存任何记忆。" : "记忆开关已关闭，豆包当前没有保存的记忆。"));
      return;
    }

    for (const item of expanded ? memories : memories.slice(0, VISIBLE_ROWS)) {
      list.append(buildItem(item));
    }
    if (memories.length > VISIBLE_ROWS) {
      const more = document.createElement("button");
      more.type = "button";
      more.className = "memory-toggle";
      more.textContent = expanded
        ? "收起"
        : `展开全部（还有 ${memories.length - VISIBLE_ROWS} 条）`;
      more.addEventListener("click", () => {
        expanded = !expanded;
        render();
      });
      list.append(more);
    }
  }

  function buildItem(item) {
    const row = document.createElement("div");
    row.className = "memory-item";
    row.dataset.id = item.id;

    const date = document.createElement("span");
    date.className = "doubao-memory-date";
    date.textContent = item.date || "—";

    const content = document.createElement("span");
    content.className = "memory-item-content";
    content.textContent = item.content || "";
    content.title = item.content || "";

    const actions = document.createElement("span");
    actions.className = "memory-item-actions";
    const remove = document.createElement("button");
    remove.type = "button";
    remove.dataset.action = "delete";
    remove.textContent = "删除";
    remove.disabled = busy;
    remove.addEventListener("click", () => void removeOne(item));
    actions.append(remove);
    row.append(date, content, actions);
    return row;
  }

  async function refresh() {
    if (busy) return;
    busy = true;
    setError("");
    setNote("");
    render();
    try {
      state = await invoke("get_doubao_memory_state");
    } catch (error) {
      setError(`读取豆包记忆失败：${error}`);
    } finally {
      busy = false;
      render();
    }
  }

  async function mutate(request, successMessage) {
    busy = true;
    setError("");
    setNote("");
    render();
    try {
      state = await request;
      expanded = false;
      setNote(successMessage, "ok");
      return true;
    } catch (error) {
      setError(String(error));
      return false;
    } finally {
      busy = false;
      render();
    }
  }

  async function removeOne(item) {
    if (busy) return;
    const preview = item.content.length > 140 ? `${item.content.slice(0, 140)}…` : item.content;
    const confirmed = window.confirm(
      `确定从豆包账号里删除这条记忆吗？删除后豆包也不会再记得它，无法恢复。\n\n${preview}`,
    );
    if (!confirmed) return;
    await mutate(invoke("delete_doubao_memory", { id: item.id }), "已从豆包账号删除这条记忆");
  }

  async function clearAll() {
    if (busy || !state?.loggedIn) return;
    const total = state.memories?.length ?? 0;
    if (!total) return;
    const confirmed = window.confirm(
      `确定清空豆包账号里的全部 ${total} 条记忆吗？豆包将不再记得这些内容，操作无法恢复。`,
    );
    if (!confirmed) return;
    await mutate(invoke("clear_doubao_memories"), "已清空豆包账号里的记忆");
  }

  toggle.addEventListener("change", async () => {
    if (busy || !state?.loggedIn) return;
    const previous = state;
    const enabled = toggle.checked;
    state = { ...state, switchOn: enabled };
    const ok = await mutate(
      invoke("set_doubao_memory_switch", { enabled }),
      enabled ? "已开启豆包记忆" : "已关闭豆包记忆",
    );
    if (!ok) {
      state = previous;
      render();
    }
  });

  trigger?.addEventListener("click", togglePanel);
  refreshButton.addEventListener("click", () => void refresh());
  clearButton.addEventListener("click", () => void clearAll());

  window.addEventListener("nibchat:doubao-login-changed", (event) => {
    const next = event.detail;
    if (!next?.loggedIn) {
      state = next ?? null;
      expanded = false;
      setError("");
      setNote("");
      render();
      return;
    }
    if (!view.hidden) void refresh();
  });

  new MutationObserver(() => {
    if (!view.hidden) void refresh();
  }).observe(view, { attributes: true, attributeFilter: ["hidden"] });

  render();
  return { reload: refresh };
}
