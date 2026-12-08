import { invoke } from "@tauri-apps/api/core";

export function initPromptSettings() {
  const input = document.querySelector("#system-prompt");
  const hint = document.querySelector("#system-prompt-hint");
  const save = document.querySelector("#system-prompt-save");
  const reset = document.querySelector("#system-prompt-reset");
  const error = document.querySelector("#system-prompt-error");
  const view = document.querySelector("#settings-view");
  if (!input) return;

  let defaultPrompt = "";

  function setError(text) {
    error.hidden = !text;
    error.textContent = text || "";
  }

  function refreshHint() {
    if (input.value.trim() === defaultPrompt.trim()) {
      hint.textContent = "与默认一致";
    } else {
      hint.textContent = "已自定义";
    }
  }

  async function load() {
    setError("");
    try {
      const result = await invoke("get_system_prompt");
      defaultPrompt = result?.defaultPrompt ?? "";
      input.value = result?.prompt ?? defaultPrompt;
      refreshHint();
    } catch (reason) {
      setError(String(reason));
    }
  }

  async function persist(text) {
    setError("");
    try {
      await invoke("set_system_prompt", { prompt: text });
      refreshHint();
    } catch (reason) {
      setError(String(reason));
    }
  }

  save.addEventListener("click", () => void persist(input.value));
  reset.addEventListener("click", () => {
    input.value = defaultPrompt;
    void persist(defaultPrompt);
  });
  input.addEventListener("input", () => setError(""));

  new MutationObserver(() => {
    if (!view.hidden) void load();
  }).observe(view, { attributes: true, attributeFilter: ["hidden"] });

  void load();
  return { reload: load };
}
