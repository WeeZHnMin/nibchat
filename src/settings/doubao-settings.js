import { invoke } from "@tauri-apps/api/core";
import { ask } from "@tauri-apps/plugin-dialog";

export function initDoubaoSettings() {
  const title = document.querySelector("#doubao-status-title");
  const hint = document.querySelector("#doubao-status-hint");
  const badge = document.querySelector("#doubao-status-badge");
  const loginButton = document.querySelector("#doubao-login");
  const checkButton = document.querySelector("#doubao-check");
  const logoutButton = document.querySelector("#doubao-logout");
  const errorLabel = document.querySelector("#doubao-error");
  const noteLabel = document.querySelector("#doubao-note");
  const pathLabel = document.querySelector("#doubao-identity-path");
  const view = document.querySelector("#settings-view");

  let busy = false;
  let lastLoginKey = null;
  let lastVerifiedAt = 0;
  let lastVerifiedKey = null;
  let lastOnline = null;
  const POLL_MS = 60_000;
  const VERIFY_INTERVAL_MS = 30 * 60_000;
  const VERIFY_NEAR_EXPIRY_SEC = 24 * 3600;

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
    logoutButton.disabled = value;
    loginButton.classList.toggle("is-testing", value);
    checkButton.classList.toggle("is-testing", value);
    loginButton.setAttribute("aria-busy", String(value));
    checkButton.setAttribute("aria-busy", String(value));
  }

  function renderState(state) {
    const loginKey = state
      ? `${state.loggedIn}|${state.userId}|${state.nickname}|${state.verified ?? ""}`
      : "unknown";
    if (loginKey !== lastLoginKey) {
      lastLoginKey = loginKey;
      window.dispatchEvent(
        new CustomEvent("nibchat:doubao-login-changed", { detail: state ?? null }),
      );
    }
    if (state?.identityPath) {
      pathLabel.textContent = state.identityPath;
      pathLabel.title = state.identityPath;
    }

    logoutButton.hidden = !state?.loggedIn;
    if (!state) {
      title.textContent = "尚未检测";
      hint.textContent = "点击「检测登录状态」查看当前账号";
      badge.textContent = "未知";
      badge.className = "setting-status";
      return;
    }
    if (state.loggedIn) {
      const label = state.nickname || state.userId || "";
      loginButton.querySelector(".button-label").textContent = "重新登录";
      if (state.verified === false) {
        title.textContent = "登录状态可能已失效";
        hint.textContent = state.problem || "豆包未确认当前登录态，请重新登录";
        badge.textContent = "疑似失效";
        badge.className = "setting-status setting-status--off";
        return;
      }
      if (state.verified !== true) {
        title.textContent = label ? `登录态已保存 · ${label}` : "登录态已保存";
        hint.textContent = state.problem || "暂时无法向豆包确认，登录态可能仍然有效";
        badge.textContent = "未验证";
        badge.className = "setting-status setting-status--off";
        return;
      }
      title.textContent = label ? `已登录 · ${label}` : "已登录";
      hint.textContent =
        state.nickname && state.userId ? `uid ${state.userId}` : "登录态已保存";
      badge.textContent = "已登录";
      badge.className = "setting-status setting-status--on";
    } else if (state.problem) {
      title.textContent = "登录态已过期";
      hint.textContent = state.problem;
      badge.textContent = "已过期";
      badge.className = "setting-status setting-status--off";
      loginButton.querySelector(".button-label").textContent = "登录豆包";
    } else {
      title.textContent = "尚未登录";
      hint.textContent = "点击下方按钮，在弹出的浏览器里登录豆包";
      badge.textContent = "未登录";
      badge.className = "setting-status setting-status--off";
      loginButton.querySelector(".button-label").textContent = "登录豆包";
    }
  }

  function needsOnlineVerify(localState) {
    if (!localState?.loggedIn) return false;
    const key = `${localState.userId}|${localState.expiresAt ?? ""}`;
    if (key !== lastVerifiedKey) return true;
    const now = Date.now();
    if (now - lastVerifiedAt >= VERIFY_INTERVAL_MS) return true;
    const expires = Number(localState.expiresAt) * 1000;
    if (expires > 0 && expires - now <= VERIFY_NEAR_EXPIRY_SEC * 1000) return true;
    return false;
  }

  async function detect({ quiet = false, force = false } = {}) {
    if (busy) return null;
    setError("");
    if (!quiet) setBusy(true);
    try {
      if (!force) {
        const local = await invoke("doubao_login_state");
        if (!needsOnlineVerify(local)) {
          const sameUser = lastOnline && local.loggedIn === lastOnline.loggedIn
            && (local.userId || "") === (lastOnline.userId || "");
          renderState(sameUser && local.loggedIn ? lastOnline : local);
          return local;
        }
        if (quiet && document.hidden) {
          renderState(local);
          return local;
        }
      }
      const state = await invoke("doubao_account");
      lastVerifiedAt = Date.now();
      lastOnline = state;
      lastVerifiedKey = `${state?.userId ?? ""}|${state?.expiresAt ?? ""}`;
      renderState(state);
      return state;
    } catch (error) {
      if (force) {
        try {
          renderState(await invoke("doubao_login_state"));
          return null;
        } catch {}
      }
      setError(String(error));
      return null;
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

  async function confirmLogout() {
    const message =
      "退出后本机会删除豆包的登录态，需要重新扫码登录才能再用豆包。确定退出？";
    try {
      return await ask(message, { title: "退出豆包登录", kind: "warning" });
    } catch {
      return window.confirm(message);
    }
  }

  async function logout() {
    if (busy) return;
    setError("");
    setNote("");
    if (!(await confirmLogout())) return;
    setBusy(true);
    try {
      const state = await invoke("doubao_logout");
      renderState(state);
      setNote("已退出登录，本机的登录态文件已删除", "ok");
    } catch (error) {
      setError(String(error));
    } finally {
      setBusy(false);
    }
  }

  loginButton.addEventListener("click", () => void login());
  checkButton.addEventListener("click", () => void detect({ force: true }));
  logoutButton.addEventListener("click", () => void logout());

  new MutationObserver(() => {
    if (!view.hidden) void detect({ quiet: true });
  }).observe(view, { attributes: true, attributeFilter: ["hidden"] });

  window.setInterval(() => {
    if (document.hidden || busy) return;
    void detect({ quiet: true });
  }, POLL_MS);

  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) void detect({ quiet: true });
  });

  void detect({ quiet: true });
}
