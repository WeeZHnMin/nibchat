import { invoke } from "@tauri-apps/api/core";

export function initAccountSettings() {
  const title = document.querySelector("#account-status-title");
  const hint = document.querySelector("#account-status-hint");
  const badge = document.querySelector("#account-status-badge");
  const loggedIn = document.querySelector("#account-logged-in");
  const loggedOut = document.querySelector("#account-logged-out");
  const userLine = document.querySelector("#account-user-line");
  const serverLine = document.querySelector("#account-server-line");
  const refreshButton = document.querySelector("#account-refresh");
  const logoutButton = document.querySelector("#account-logout");
  const tabLogin = document.querySelector("#account-tab-login");
  const tabRegister = document.querySelector("#account-tab-register");
  const loginForm = document.querySelector("#account-login-form");
  const registerForm = document.querySelector("#account-register-form");
  const loginUsername = document.querySelector("#account-login-username");
  const loginPassword = document.querySelector("#account-login-password");
  const loginSubmit = document.querySelector("#account-login-submit");
  const registerUsername = document.querySelector("#account-register-username");
  const registerEmail = document.querySelector("#account-register-email");
  const registerPassword = document.querySelector("#account-register-password");
  const registerSend = document.querySelector("#account-register-send");
  const registerCode = document.querySelector("#account-register-code");
  const registerSubmit = document.querySelector("#account-register-submit");
  const error = document.querySelector("#account-error");
  const note = document.querySelector("#account-note");
  const view = document.querySelector("#settings-view");
  if (!title) return;

  let busy = false;
  let mode = "login";

  function setError(text) {
    error.hidden = !text;
    error.textContent = text || "";
  }

  function setNote(text, tone = "ok") {
    note.hidden = !text;
    note.textContent = text || "";
    note.className = `settings-note${tone ? ` is-${tone}` : ""}`;
  }

  function setBusy(value) {
    busy = value;
    for (const button of [refreshButton, logoutButton, loginSubmit, registerSend, registerSubmit]) {
      if (button) button.disabled = value;
    }
    refreshButton?.classList.toggle("is-testing", value);
  }

  function setMode(next) {
    mode = next;
    tabLogin.classList.toggle("is-active", mode === "login");
    tabRegister.classList.toggle("is-active", mode === "register");
    tabLogin.setAttribute("aria-selected", String(mode === "login"));
    tabRegister.setAttribute("aria-selected", String(mode === "register"));
    loginForm.hidden = mode !== "login";
    registerForm.hidden = mode !== "register";
    setError("");
    setNote("");
  }

  function render(state) {
    const logged = Boolean(state?.loggedIn);
    loggedIn.hidden = !logged;
    loggedOut.hidden = logged;
    if (serverLine) serverLine.textContent = state?.server ? `服务器：${state.server}` : "";
    if (logged) {
      title.textContent = state.username ? `已登录 · ${state.username}` : "已登录";
      hint.textContent = state.email || "NibChat 官方账号";
      badge.textContent = "已登录";
      badge.className = "setting-status setting-status--on";
      const expires = state.expiresAt ? ` · 有效期至 ${state.expiresAt}` : "";
      userLine.textContent = `${state.username || ""}${state.email ? `（${state.email}）` : ""}${expires}`;
    } else {
      title.textContent = "尚未登录";
      hint.textContent = "登录后可在对话里使用官方知识库（RAG）存储与查询";
      badge.textContent = "未登录";
      badge.className = "setting-status setting-status--off";
      userLine.textContent = "";
    }
    if (state?.problem) setError(state.problem);
  }

  async function load() {
    try {
      render(await invoke("get_account_state"));
    } catch (reason) {
      setError(String(reason));
    }
  }

  async function refresh({ quiet = false } = {}) {
    if (busy) return null;
    setError("");
    if (!quiet) setBusy(true);
    try {
      const state = await invoke("account_refresh");
      render(state);
      if (state?.problem) setError(state.problem);
      else if (!quiet) setNote("登录状态有效");
      return state;
    } catch (reason) {
      setError(String(reason));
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
    try {
      const state = await invoke("account_login", {
        username: loginUsername.value.trim(),
        password: loginPassword.value,
      });
      render(state);
      loginPassword.value = "";
      setNote("登录成功，登录态已保存到本机");
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }

  async function sendCode() {
    if (busy) return;
    setError("");
    setNote("");
    setBusy(true);
    try {
      const result = await invoke("account_register_request_code", {
        username: registerUsername.value.trim(),
        email: registerEmail.value.trim(),
        password: registerPassword.value,
      });
      const minutes = Math.max(1, Math.round(Number(result?.expiresIn) || 600) / 60);
      setNote(`验证码已发送到邮箱，${minutes} 分钟内有效`);
      registerCode.focus();
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }

  async function verify() {
    if (busy) return;
    setError("");
    setNote("");
    setBusy(true);
    try {
      const state = await invoke("account_register_verify", {
        email: registerEmail.value.trim(),
        code: registerCode.value.trim(),
      });
      render(state);
      registerPassword.value = "";
      registerCode.value = "";
      setNote("注册成功，已登录");
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }

  async function logout() {
    if (busy) return;
    setError("");
    setNote("");
    setBusy(true);
    try {
      const state = await invoke("account_logout");
      render(state);
      setNote("已退出登录");
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }

  tabLogin.addEventListener("click", () => setMode("login"));
  tabRegister.addEventListener("click", () => setMode("register"));
  loginSubmit.addEventListener("click", () => void login());
  registerSend.addEventListener("click", () => void sendCode());
  registerSubmit.addEventListener("click", () => void verify());
  refreshButton.addEventListener("click", () => void refresh());
  logoutButton.addEventListener("click", () => void logout());

  for (const input of [loginUsername, loginPassword]) {
    input.addEventListener("keydown", (event) => {
      if (event.key === "Enter" && !event.isComposing) {
        event.preventDefault();
        void login();
      }
    });
  }
  registerPassword.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && !event.isComposing) {
      event.preventDefault();
      void sendCode();
    }
  });
  registerCode.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && !event.isComposing) {
      event.preventDefault();
      void verify();
    }
  });

  new MutationObserver(() => {
    if (!view.hidden) void refresh({ quiet: true });
  }).observe(view, { attributes: true, attributeFilter: ["hidden"] });

  void load();
}
