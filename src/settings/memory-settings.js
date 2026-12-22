import { invoke } from "@tauri-apps/api/core";

const KIND_LABELS = {
  fact: "信息",
  preference: "偏好",
  instruction: "约定",
};

export function initMemorySettings() {
  const list = document.querySelector("#memory-list");
  const count = document.querySelector("#memory-list-count");
  const addButton = document.querySelector("#memory-add");
  const clearButton = document.querySelector("#memory-clear-all");
  const error = document.querySelector("#memory-error");
  const note = document.querySelector("#memory-note");
  const view = document.querySelector("#settings-view");
  if (!list) return;

  let rows = [];
  let editingId = null;
  let adding = false;
  let expanded = false;
  const COLLAPSED_ROWS = 4;
  let toggleButton = null;

  function setError(text) {
    error.hidden = !text;
    error.textContent = text || "";
  }

  function setNote(text, tone = "ok") {
    note.hidden = !text;
    note.textContent = text || "";
    note.className = `settings-note${tone ? ` is-${tone}` : ""}`;
  }

  function kindLabel(kind) {
    return KIND_LABELS[kind] || kind || "信息";
  }

  function render() {
    list.replaceChildren();
    list.classList.toggle("is-expanded", expanded);
    count.textContent = `已存 ${rows.length} / 50 条`;
    clearButton.disabled = rows.length === 0;

    if (adding) {
      list.append(buildEditor({ id: null, content: "", kind: "fact" }, true));
    }
    if (!rows.length && !adding) {
      const empty = document.createElement("p");
      empty.className = "memory-empty";
      empty.textContent = "还没有记忆。模型可以通过 memory_save 记住你的偏好，你也可以点右上角「添加一条」。";
      list.append(empty);
      clearToggle();
      return;
    }

    const visible = expanded ? rows : rows.slice(0, COLLAPSED_ROWS);
    for (const row of visible) {
      if (editingId === row.id) {
        list.append(buildEditor(row, false));
        continue;
      }
      list.append(buildItem(row));
    }
    renderToggle();
  }

  function clearToggle() {
    toggleButton?.remove();
    toggleButton = null;
  }

  function renderToggle() {
    if (!toggleButton) {
      toggleButton = document.createElement("button");
      toggleButton.type = "button";
      toggleButton.className = "memory-toggle";
      toggleButton.addEventListener("click", () => {
        expanded = !expanded;
        render();
      });
    }
    toggleButton.remove();
    if (rows.length <= COLLAPSED_ROWS) {
      toggleButton = null;
      return;
    }
    toggleButton.textContent = expanded
      ? "收起"
      : `展开全部（还有 ${rows.length - COLLAPSED_ROWS} 条）`;
    list.after(toggleButton);
  }

  function buildItem(row) {
    const item = document.createElement("div");
    item.className = "memory-item";
    item.dataset.id = row.id;

    const kind = document.createElement("span");
    kind.className = "memory-item-kind";
    kind.textContent = kindLabel(row.kind);

    const content = document.createElement("span");
    content.className = "memory-item-content";
    content.textContent = row.content;
    content.title = row.content;

    const actions = document.createElement("span");
    actions.className = "memory-item-actions";

    const edit = document.createElement("button");
    edit.type = "button";
    edit.dataset.action = "edit";
    edit.textContent = "编辑";
    edit.addEventListener("click", () => startEdit(row.id));

    const remove = document.createElement("button");
    remove.type = "button";
    remove.dataset.action = "delete";
    remove.textContent = "删除";
    remove.addEventListener("click", () => void removeRow(row.id));

    actions.append(edit, remove);
    item.append(kind, content, actions);
    return item;
  }

  function buildEditor(row, isNew) {
    const item = document.createElement("div");
    item.className = "memory-item";
    const editor = document.createElement("div");
    editor.className = "memory-item-editor";

    const textarea = document.createElement("textarea");
    textarea.value = row.content || "";
    textarea.placeholder = "一句话描述关于用户的长期信息或偏好…";
    textarea.maxLength = 200;
    textarea.addEventListener("input", () => setError(""));

    const actions = document.createElement("div");
    actions.className = "memory-item-editor-actions";

    const cancel = document.createElement("button");
    cancel.type = "button";
    cancel.className = "plain-button";
    cancel.textContent = "取消";
    cancel.addEventListener("click", () => {
      editingId = null;
      adding = false;
      render();
    });

    const save = document.createElement("button");
    save.type = "button";
    save.className = "primary-button";
    save.textContent = "保存";
    save.addEventListener("click", () => void saveEditor(row.id, textarea.value));

    actions.append(cancel, save);
    editor.append(textarea, actions);
    item.append(editor);
    if (isNew) window.setTimeout(() => textarea.focus(), 0);
    return item;
  }

  async function saveEditor(id, value) {
    const content = value.trim();
    if (!content) {
      setError("记忆内容不能为空");
      return;
    }
    setError("");
    try {
      if (id) await invoke("update_memory", { id, content });
      else await invoke("create_memory", { content, kind: "fact" });
      editingId = null;
      adding = false;
      await load(true);
    } catch (reason) {
      setError(String(reason));
    }
  }

  function startEdit(id) {
    setError("");
    adding = false;
    editingId = id;
    render();
  }

  async function removeRow(id) {
    setError("");
    try {
      await invoke("remove_memory", { id });
      if (editingId === id) editingId = null;
      await load(true);
    } catch (reason) {
      setError(String(reason));
    }
  }

  async function clearAll() {
    if (!rows.length) return;
    const confirmed = window.confirm(`确定清空全部 ${rows.length} 条个人记忆吗？此操作不可恢复。`);
    if (!confirmed) return;
    setError("");
    try {
      await invoke("clear_memories");
      editingId = null;
      adding = false;
      await load(true);
    } catch (reason) {
      setError(String(reason));
    }
  }

  async function load(quiet = false) {
    if (!quiet) {
      setError("");
      setNote("");
    }
    try {
      rows = (await invoke("list_memories")) ?? [];
      render();
    } catch (reason) {
      setError(`读取记忆失败：${reason}`);
    }
  }

  addButton.addEventListener("click", () => {
    setError("");
    editingId = null;
    adding = true;
    render();
  });
  clearButton.addEventListener("click", () => void clearAll());

  new MutationObserver(() => {
    if (!view.hidden) void load();
  }).observe(view, { attributes: true, attributeFilter: ["hidden"] });

  void load();
  return { reload: load };
}
