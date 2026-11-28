import { invoke } from "@tauri-apps/api/core";

/** 豆包登录：拉浏览器登录、检测登录态、显示当前状态。 */
export function initDoubaoSettings() {
  const title = document.querySelector("#doubao-status-title");
  const hint = document.querySelector("#doubao-status-hint");
  const badge = document.querySelector("#doubao-status-badge");
  const loginButton = document.querySelector("#doubao-login");
  const checkButton = document.querySelector("#doubao-check");
  const errorLabel = document.querySelector("#doubao-error");
  const noteLabel = document.querySelector("#doubao-note");
  const pathLabel = document.querySelector("#doubao-identity-path");
  const view = document.querySelector("#settings-view");

  let busy = false;

  function setError(text) {
    errorLabel.hidden = !text;
    errorLabel.textContent = text || "";
  }

  function setNote(text, state = "ok") {
    noteLabel.hidden = !text;
    noteLabel.textContent = text || "";
    noteLabel.classList.toggle("is-error", state === "error");
    noteLabel.classList.toggle("is-ok", state === "ok");
  }

  function setBusy(value) {
    busy = value;
    loginButton.disabled = value;
    checkButton.disabled = value;
    loginButton.classList.toggle("is-testing", value);
    checkButton.classList.toggle("is-testing", value);
    loginButton.setAttribute("aria-busy", String(value));
    checkButton.setAttribute("aria-busy", String(value));
  }

  function renderState(state) {
    if (state?.identityPath) {
      pathLabel.textContent = state.identityPath;
      pathLabel.title = state.identityPath;
    }
    if (!state) {
      title.textContent = "尚未检测";
      hint.textContent = "点击「检测登录状态」查看当前账号";
      badge.textContent = "未知";
      badge.className = "setting-status";
      return;
    }
    if (state.loggedIn) {
      const label = state.nickname || state.userId || "";
      title.textContent = label ? `已登录 · ${label}` : "已登录";
      hint.textContent =
        state.nickname && state.userId ? `uid ${state.userId}` : "登录态已保存";
      badge.textContent = "已登录";
      badge.className = "setting-status setting-status--on";
      loginButton.querySelector(".button-label").textContent = "重新登录";
    } else {
      title.textContent = "尚未登录";
      hint.textContent = "点击下方按钮，在弹出的浏览器里登录豆包";
      badge.textContent = "未登录";
      badge.className = "setting-status setting-status--off";
      loginButton.querySelector(".button-label").textContent = "登录豆包";
    }
  }

  /** 检测登录。先走带昵称的版本，失败再退回纯本地判断。 */
  async function detect({ quiet = false } = {}) {
    if (busy) return null;
    setError("");
    if (!quiet) setBusy(true);
    try {
      const state = await invoke("doubao_account");
      renderState(state);
      return state;
    } catch (error) {
      try {
        renderState(await invoke("doubao_login_state"));
        return null;
      } catch {
        setError(String(error));
        return null;
      }
    } finally {
      if (!quiet) setBusy(false);
    }
  }

  async function login() {
    if (busy) return;
    setError("");
    setNote("");
    setBusy(true);
    setNote("正在打开浏览器，请在弹出的窗口里登录豆包。完成前请勿关闭窗口。");
    try {
      await invoke("doubao_login");
      // 登录脚本只抓登录态，昵称要再请求一次页面
      const state = await invoke("doubao_account").catch(() => null);
      if (state) renderState(state);
      if (state?.loggedIn) {
        setNote("登录成功，登录态已保存到本机", "ok");
      } else {
        setNote("登录流程结束，但没有拿到有效的登录态", "error");
      }
    } catch (error) {
      setError(String(error));
    } finally {
      setBusy(false);
    }
  }

  loginButton.addEventListener("click", () => void login());
  checkButton.addEventListener("click", () => void detect());

  // 设置页每次打开都刷新一次状态
  new MutationObserver(() => {
    if (!view.hidden) void detect({ quiet: true });
  }).observe(view, { attributes: true, attributeFilter: ["hidden"] });

  void detect({ quiet: true });
}
