import { invoke } from "@tauri-apps/api/core";

export function initAccountSettings({ onOpenKnowledge } = {}) {
  const title = document.querySelector("#account-status-title");
  const hint = document.querySelector("#account-status-hint");
  const badge = document.querySelector("#account-status-badge");
  const loggedIn = document.querySelector("#account-logged-in");
  const loggedOut = document.querySelector("#account-logged-out");
  const userLine = document.querySelector("#account-user-line");
  const refreshButton = document.querySelector("#account-refresh");
  const logoutButton = document.querySelector("#account-logout");
  const knowledgeButton = document.querySelector("#account-knowledge");
  const usernameToggle = document.querySelector("#account-change-username-toggle");
  const usernameForm = document.querySelector("#account-change-username-form");
  const usernameInput = document.querySelector("#account-change-username-input");
  const usernameSubmit = document.querySelector("#account-change-username-submit");
  const changeToggle = document.querySelector("#account-change-toggle");
  const changeForm = document.querySelector("#account-change-form");
  const changeOld = document.querySelector("#account-change-old");
  const changeNew = document.querySelector("#account-change-new");
  const changeConfirm = document.querySelector("#account-change-confirm");
  const changeSubmit = document.querySelector("#account-change-submit");
  const tabLogin = document.querySelector("#account-tab-login");
  const tabRegister = document.querySelector("#account-tab-register");
  const tabReset = document.querySelector("#account-tab-reset");
  const loginForm = document.querySelector("#account-login-form");
  const registerForm = document.querySelector("#account-register-form");
  const resetForm = document.querySelector("#account-reset-form");
  const loginEmail = document.querySelector("#account-login-email");
  const loginPassword = document.querySelector("#account-login-password");
  const loginSubmit = document.querySelector("#account-login-submit");
  const rememberCheckbox = document.querySelector("#account-remember-password");
  const switchButton = document.querySelector("#account-switch");
  const forgotButton = document.querySelector("#account-forgot");
  const registerUsername = document.querySelector("#account-register-username");
  const registerEmail = document.querySelector("#account-register-email");
  const registerPassword = document.querySelector("#account-register-password");
  const registerSend = document.querySelector("#account-register-send");
  const registerCode = document.querySelector("#account-register-code");
  const registerSubmit = document.querySelector("#account-register-submit");
  const resetEmail = document.querySelector("#account-reset-email");
  const resetSend = document.querySelector("#account-reset-send");
  const resetCode = document.querySelector("#account-reset-code");
  const resetPassword = document.querySelector("#account-reset-password");
  const resetSubmit = document.querySelector("#account-reset-submit");
  const error = document.querySelector("#account-error");
  const note = document.querySelector("#account-note");
  const view = document.querySelector("#settings-view");
  if (!title) return;

  let busy = false;
  let mode = "login";
  let collapsed = false;
  let savedAccounts = [];

  const fieldErrors = new Map();

  function fieldErrorFor(input) {
    let node = fieldErrors.get(input);
    if (node) return node;
    node = document.createElement("p");
    node.className = "account-field-error";
    node.setAttribute("role", "alert");
    node.hidden = true;
    input.closest(".setting-field")?.append(node);
    fieldErrors.set(input, node);
    input.addEventListener("input", () => clearFieldError(input));
    return node;
  }

  function clearFieldError(input) {
    const node = fieldErrors.get(input);
    if (node) {
      node.hidden = true;
      node.textContent = "";
    }
    input.classList.remove("is-invalid");
    input.removeAttribute("aria-invalid");
  }

  function clearFieldErrors() {
    for (const input of fieldErrors.keys()) clearFieldError(input);
  }

  function showFieldError(input, message) {
    if (!input) {
      setError(message);
      return;
    }
    const node = fieldErrorFor(input);
    node.textContent = message;
    node.hidden = false;
    input.classList.add("is-invalid");
    input.setAttribute("aria-invalid", "true");
    input.focus();
  }

  function currentPasswordInput() {
    if (!loggedOut.hidden) {
      if (mode === "register") return registerPassword;
      if (mode === "reset") return resetPassword;
      return loginPassword;
    }
    return changeNew;
  }

  function resolveFieldInput(field) {
    if (!loggedOut.hidden) {
      if (mode === "register") {
        if (field === "username") return registerUsername;
        if (field === "email") return registerEmail;
        if (field === "password") return registerPassword;
        if (field === "code") return registerCode;
      } else if (mode === "reset") {
        if (field === "email") return resetEmail;
        if (field === "code") return resetCode;
        if (field === "new_password" || field === "password") return resetPassword;
      } else {
        if (field === "email" || field === "username") return loginEmail;
        if (field === "password") return loginPassword;
      }
    } else {
      if (field === "username") return usernameInput;
      if (field === "old_password") return changeOld;
      if (field === "new_password") return changeNew;
    }
    return null;
  }

  function setError(text) {
    const raw = String(text ?? "");
    const index = raw.indexOf("|");
    if (index > 0) {
      const field = raw.slice(0, index);
      const message = raw.slice(index + 1);
      if (field !== "general") {
        const input = resolveFieldInput(field);
        if (input) {
          error.hidden = true;
          error.textContent = "";
          showFieldError(input, message);
          return;
        }
      }
      error.hidden = !message;
      error.textContent = message;
      return;
    }
    error.hidden = !raw;
    error.textContent = raw;
  }

  function setNote(text, tone = "ok") {
    note.hidden = !text;
    note.textContent = text || "";
    note.className = `settings-note${tone ? ` is-${tone}` : ""}`;
  }

  function setBusy(value) {
    busy = value;
    for (const button of [
      refreshButton,
      logoutButton,
      changeToggle,
      changeSubmit,
      usernameToggle,
      usernameSubmit,
      knowledgeButton,
      loginSubmit,
      registerSend,
      registerSubmit,
      forgotButton,
      resetSend,
      resetSubmit,
    ]) {
      if (button) button.disabled = value;
    }
    refreshButton?.classList.toggle("is-testing", value);
  }

  const forms = [
    ["login", loginForm],
    ["register", registerForm],
    ["reset", resetForm],
  ];
  const formsBox = document.querySelector("#account-forms");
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

  function setCollapsed(next, { animate = true } = {}) {
    if (collapsed === next) return;
    collapsed = next;
    for (const tab of [tabLogin, tabRegister, tabReset]) {
      tab?.setAttribute("aria-expanded", String(!collapsed));
    }
    if (!formsBox) return;
    if (!animate) {
      formsBox.style.height = collapsed ? "0px" : "";
      formsBox.style.opacity = collapsed ? "0" : "";
      formsBox.style.marginTop = collapsed ? "0px" : "";
      formsBox.style.pointerEvents = collapsed ? "none" : "";
      if (collapsed) formsBox.setAttribute("inert", "");
      else formsBox.removeAttribute("inert");
      return;
    }
    const fromHeight = formsBox.getBoundingClientRect().height;
    formsBox.style.transition = "none";
    formsBox.style.height = `${fromHeight}px`;
    formsBox.style.opacity = collapsed ? "1" : "0";
    formsBox.style.marginTop = collapsed ? "" : "0px";
    formsBox.style.pointerEvents = "";
    formsBox.removeAttribute("inert");
    void formsBox.offsetHeight;
    formsBox.style.transition = "";
    if (collapsed) {
      formsBox.style.height = "0px";
      formsBox.style.opacity = "0";
      formsBox.style.marginTop = "0px";
    } else {
      formsBox.style.height = "auto";
      const targetHeight = formsBox.getBoundingClientRect().height;
      formsBox.style.height = `${fromHeight}px`;
      void formsBox.offsetHeight;
      formsBox.style.height = `${targetHeight}px`;
      formsBox.style.opacity = "1";
      formsBox.style.marginTop = "";
    }
    finishAfter(formsBox, 200, () => {
      if (collapsed) {
        formsBox.style.height = "0px";
        formsBox.style.opacity = "0";
        formsBox.style.marginTop = "0px";
        formsBox.style.pointerEvents = "none";
        formsBox.setAttribute("inert", "");
      } else {
        formsBox.style.height = "";
        formsBox.style.opacity = "";
        formsBox.style.marginTop = "";
        formsBox.style.pointerEvents = "";
        formsBox.removeAttribute("inert");
      }
    });
  }

  function switchForm(from, target) {
    if (animating || from === target || !formsBox || collapsed) return;
    animating = true;
    const MS = 200;
    const fromHeight = formsBox.getBoundingClientRect().height;

    from.hidden = false;
    from.style.position = "absolute";
    from.style.top = "0";
    from.style.left = "0";
    from.style.right = "0";
    from.style.opacity = "1";
    from.style.pointerEvents = "none";

    target.hidden = false;
    target.style.opacity = "0";
    target.style.pointerEvents = "none";

    formsBox.style.height = "auto";
    const targetHeight = formsBox.getBoundingClientRect().height;

    formsBox.style.height = `${fromHeight}px`;
    void formsBox.offsetHeight;
    formsBox.style.height = `${targetHeight}px`;
    target.style.opacity = "1";
    from.style.opacity = "0";

    finishAfter(formsBox, MS, () => {
      animating = false;
      from.hidden = true;
      from.style.position = "";
      from.style.top = "";
      from.style.left = "";
      from.style.right = "";
      from.style.opacity = "";
      from.style.pointerEvents = "";
      target.style.opacity = "";
      target.style.pointerEvents = "";
      formsBox.style.height = "";
    });
  }

  function setMode(next, { animate = true } = {}) {
    const prev = mode;
    mode = next;
    for (const [tab, name] of [
      [tabLogin, "login"],
      [tabRegister, "register"],
      [tabReset, "reset"],
    ]) {
      tab.classList.toggle("is-active", mode === name);
      tab.setAttribute("aria-selected", String(mode === name));
    }
    const from = forms.find(([name]) => name === prev)?.[1];
    const target = forms.find(([name]) => name === mode)?.[1];
    if (animate && prev !== mode && target) {
      switchForm(from, target);
    } else {
      loginForm.hidden = mode !== "login";
      registerForm.hidden = mode !== "register";
      resetForm.hidden = mode !== "reset";
    }
    clearFieldErrors();
    setError("");
    setNote("");
  }

  function render(state) {
    const logged = Boolean(state?.loggedIn);
    window.dispatchEvent(new CustomEvent("nibchat:account-changed", { detail: { loggedIn: logged } }));
    if (logged) closeSwitcher();
    loggedIn.hidden = !logged;
    loggedOut.hidden = logged;
    usernameToggle.hidden = !logged;
    if (!logged) {
      changeForm.hidden = true;
      usernameForm.hidden = true;
    }
    if (logged) {
      title.textContent = state.username ? `已登录 · ${state.username}` : "已登录";
      hint.textContent = state.email || "NibChat 官方账号";
      badge.textContent = "已登录";
      badge.className = "setting-status setting-status--on";
      userLine.textContent = `${state.username || ""}${state.email ? `（${state.email}）` : ""}`;
    } else {
      title.textContent = "尚未登录";
      hint.textContent = "登录后可在对话里使用官方知识库（RAG）存储与查询";
      badge.textContent = "未登录";
      badge.className = "setting-status setting-status--off";
      userLine.textContent = "";
    }
    if (state?.problem) setError(state.problem);
  }

  function savedFor(email) {
    const key = email.trim().toLowerCase();
    return savedAccounts.find((item) => item.email.toLowerCase() === key) ?? null;
  }

  function renderSwitcher() {
    if (!switchButton) return;
    switchButton.hidden = savedAccounts.length === 0;
  }

  async function refreshSaved() {
    try {
      savedAccounts = (await invoke("get_remembered_accounts")) ?? [];
    } catch {
      savedAccounts = [];
    }
    renderSwitcher();
  }

  function fillSaved(entry) {
    if (!entry) return;
    loginEmail.value = entry.email;
    loginPassword.value = entry.remember ? entry.password || "" : "";
    rememberCheckbox.checked = Boolean(entry.remember && entry.password);
    clearFieldErrors();
    setError("");
  }

  async function syncRemembered() {
    await refreshSaved();
    if (savedAccounts.length === 0) return;
    const current = savedFor(loginEmail.value) ?? savedAccounts[savedAccounts.length - 1];
    if (!current) return;
    if (!loginEmail.value.trim()) fillSaved(current);
    else if (!loginPassword.value && current.remember && current.password) {
      loginPassword.value = current.password;
      rememberCheckbox.checked = true;
    }
  }

  let switcherEl = null;

  function closeSwitcher() {
    if (!switcherEl) return;
    switcherEl.remove();
    switcherEl = null;
    switchButton?.setAttribute("aria-expanded", "false");
    document.removeEventListener("pointerdown", onOutsidePointer, true);
    document.removeEventListener("keydown", onSwitcherKey, true);
  }

  function onOutsidePointer(event) {
    if (!switcherEl || switcherEl.contains(event.target) || switchButton?.contains(event.target)) {
      return;
    }
    closeSwitcher();
  }

  function onSwitcherKey(event) {
    if (event.key === "Escape" && switcherEl) {
      event.preventDefault();
      event.stopPropagation();
      closeSwitcher();
      switchButton?.focus();
    }
  }

  function buildAvatar(email) {
    const avatar = document.createElement("span");
    avatar.className = "account-option-avatar";
    avatar.textContent = (email.trim()[0] || "?").toUpperCase();
    return avatar;
  }

  function renderSwitcherList(current) {
    if (!switcherEl) return;
    switcherEl.replaceChildren();
    for (const entry of savedAccounts.slice().reverse()) {
      const row = document.createElement("div");
      row.className = "account-option-row";
      const isCurrent = entry.email.toLowerCase() === current;
      row.classList.toggle("is-current", isCurrent);

      const option = document.createElement("button");
      option.type = "button";
      option.className = "account-option";
      option.setAttribute("role", "menuitem");
      const email = document.createElement("span");
      email.className = "account-option-email";
      email.textContent = entry.email;
      email.title = entry.email;
      option.append(buildAvatar(entry.email), email);

      const remove = document.createElement("button");
      remove.type = "button";
      remove.className = "account-option-remove";
      remove.setAttribute("aria-label", `移除 ${entry.email}`);
      remove.title = "从已保存账号中移除";
      remove.textContent = "×";

      option.addEventListener("click", () => {
        fillSaved(entry);
        closeSwitcher();
      });
      remove.addEventListener("click", (event) => {
        event.stopPropagation();
        void forgetSaved(entry);
      });
      row.append(option, remove);
      switcherEl.append(row);
    }
  }

  function openSwitcher() {
    if (!switchButton || savedAccounts.length === 0) return;
    closeSwitcher();
    const field = loginEmail.closest(".setting-field");
    const anchor = loginEmail.closest(".account-email-wrap") ?? loginEmail;
    const rect = anchor.getBoundingClientRect();
    const list = document.createElement("div");
    list.className = "account-dropdown";
    list.setAttribute("role", "menu");
    list.setAttribute("aria-label", "已保存的账号");
    const margin = 8;
    const width = Math.max(rect.width, 200);
    const left = Math.min(rect.left, window.innerWidth - width - margin);
    list.style.left = `${Math.max(margin, left)}px`;
    list.style.top = `${rect.bottom + 4}px`;
    list.style.width = `${width}px`;
    const maxHeight = Math.max(120, Math.min(260, window.innerHeight - rect.bottom - margin - 4));
    list.style.maxHeight = `${maxHeight}px`;
    document.body.append(list);
    switcherEl = list;
    switchButton.setAttribute("aria-expanded", "true");
    const current = loginEmail.value.trim().toLowerCase();
    renderSwitcherList(current);
    document.addEventListener("pointerdown", onOutsidePointer, true);
    document.addEventListener("keydown", onSwitcherKey, true);
    if (field) void field;
  }

  async function forgetSaved(entry) {
    try {
      savedAccounts = (await invoke("forget_account", { email: entry.email })) ?? [];
    } catch (error) {
      setError(String(error));
    }
    renderSwitcher();
    if (entry.email.toLowerCase() === loginEmail.value.trim().toLowerCase()) {
      loginPassword.value = "";
      rememberCheckbox.checked = false;
    }
    if (switcherEl) {
      if (savedAccounts.length === 0) closeSwitcher();
      else renderSwitcherList(loginEmail.value.trim().toLowerCase());
    }
  }

  function isValidEmail(value) {
    return /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(value.trim());
  }

  function passwordProblem(value) {
    const password = String(value ?? "");
    if (!password) return "请输入密码";
    if (password.length < 8) return "密码至少 8 位";
    if (new TextEncoder().encode(password).length > 72) return "密码过长（最多 72 字节）";
    for (const ch of password) {
      const code = ch.codePointAt(0);
      if (code < 0x21 || code > 0x7e) {
        return "密码只能包含键盘可输入的英文字母、数字和半角符号，不能有空格、中文或全角字符";
      }
    }
    return "";
  }

  function minutesOf(result) {
    return Math.max(1, Math.round(Number(result?.expiresIn) || 600) / 60);
  }

  async function autoLogin() {
    try {
      const typed = loginEmail.value.trim();
      const entry = savedFor(typed) ?? (await invoke("get_remembered_login"));
      const account = entry?.email || "";
      if (!entry?.remember || !entry?.password || !account) return null;
      const state = await invoke("account_login", {
        username: account,
        password: entry.password,
      });
      render(state);
      return state;
    } catch {
      return null;
    }
  }

  async function load() {
    try {
      const state = await invoke("get_account_state");
      render(state);
      if (!state?.loggedIn) await syncRemembered();
    } catch (reason) {
      setError(String(reason));
    }
  }

  async function refresh({ quiet = false } = {}) {
    if (busy) return null;
    clearFieldErrors();
    setError("");
    if (!quiet) setBusy(true);
    try {
      const state = await invoke("account_refresh");
      render(state);
      if (state?.problem) {
        if (!state?.loggedIn && state.problem.includes("过期")) {
          const next = await autoLogin();
          if (next?.loggedIn) return next;
        }
        setError(state.problem);
      } else if (!quiet) setNote("登录状态有效");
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
    clearFieldErrors();
    setError("");
    setNote("");
    setBusy(true);
    try {
      const email = loginEmail.value.trim();
      if (!email) {
        showFieldError(loginEmail, "请输入邮箱");
        return;
      }
      if (!isValidEmail(email)) {
        showFieldError(loginEmail, "请输入正确的邮箱地址");
        return;
      }
      const password = loginPassword.value;
      const state = await invoke("account_login", {
        username: email,
        password,
      });
      if (rememberCheckbox.checked) {
        await invoke("remember_account", { email, password }).catch(() => {});
      } else {
        await invoke("record_account", { email }).catch(() => {});
      }
      await refreshSaved();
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
    clearFieldErrors();
    setError("");
    setNote("");
    const email = registerEmail.value.trim();
    if (!email) {
      showFieldError(registerEmail, "请填写邮箱");
      return;
    }
    if (!isValidEmail(email)) {
      showFieldError(registerEmail, "请输入正确的邮箱地址");
      return;
    }
    const passwordProblemText = passwordProblem(registerPassword.value);
    if (passwordProblemText) {
      showFieldError(registerPassword, passwordProblemText);
      return;
    }
    setBusy(true);
    try {
      const result = await invoke("account_register_request_code", {
        username: registerUsername.value.trim(),
        email,
        password: registerPassword.value,
      });
      setNote(`验证码已发送到邮箱，${minutesOf(result)} 分钟内有效`);
      registerCode.focus();
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }

  async function verify() {
    if (busy) return;
    clearFieldErrors();
    setError("");
    setNote("");
    const email = registerEmail.value.trim();
    const code = registerCode.value.trim();
    if (!code) {
      showFieldError(registerCode, "请输入验证码");
      return;
    }
    setBusy(true);
    try {
      const state = await invoke("account_register_verify", {
        email,
        code,
      });
      if (state?.loggedIn) {
        await invoke("record_account", { email }).catch(() => {});
        await refreshSaved();
      }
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

  async function sendResetCode() {
    if (busy) return;
    clearFieldErrors();
    setError("");
    setNote("");
    const email = resetEmail.value.trim();
    if (!email) {
      showFieldError(resetEmail, "请输入注册邮箱");
      return;
    }
    if (!isValidEmail(email)) {
      showFieldError(resetEmail, "请输入正确的邮箱地址");
      return;
    }
    setBusy(true);
    try {
      const result = await invoke("account_reset_password_request_code", {
        email,
      });
      setNote(`如果该邮箱已注册，验证码已发送，${minutesOf(result)} 分钟内有效`);
      resetCode.focus();
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }

  async function submitReset() {
    if (busy) return;
    clearFieldErrors();
    setError("");
    setNote("");
    const email = resetEmail.value.trim();
    if (!isValidEmail(email)) {
      showFieldError(resetEmail, "请输入正确的邮箱地址");
      return;
    }
    if (!resetCode.value.trim()) {
      showFieldError(resetCode, "请输入验证码");
      return;
    }
    const resetProblem = passwordProblem(resetPassword.value);
    if (resetProblem) {
      showFieldError(resetPassword, resetProblem);
      return;
    }
    setBusy(true);
    try {
      render(
        await invoke("account_reset_password_verify", {
          email,
          code: resetCode.value.trim(),
          newPassword: resetPassword.value,
        }),
      );
      resetCode.value = "";
      resetPassword.value = "";
      setMode("login");
      loginEmail.value = email;
      setNote("密码已重置，请用新密码登录");
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }

  async function changeUsername() {
    if (busy) return;
    clearFieldErrors();
    setError("");
    setNote("");
    const username = usernameInput.value.trim();
    if (!username) {
      showFieldError(usernameInput, "请输入新用户名");
      return;
    }
    setBusy(true);
    try {
      const state = await invoke("account_change_username", { username });
      render(state);
      usernameInput.value = "";
      usernameForm.hidden = true;
      setNote("用户名已修改，登录仍使用邮箱");
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }

  async function changePassword() {
    if (busy) return;
    clearFieldErrors();
    setError("");
    setNote("");
    const newProblem = passwordProblem(changeNew.value);
    if (newProblem) {
      showFieldError(changeNew, newProblem);
      return;
    }
    if (changeNew.value !== changeConfirm.value) {
      showFieldError(changeConfirm, "两次输入的新密码不一致");
      return;
    }
    setBusy(true);
    try {
      const state = await invoke("account_change_password", {
        oldPassword: changeOld.value,
        newPassword: changeNew.value,
      });
      render(state);
      changeOld.value = "";
      changeNew.value = "";
      changeConfirm.value = "";
      changeForm.hidden = true;
      setNote("密码已修改，其他设备上的登录已失效");
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }

  async function logout() {
    if (busy) return;
    clearFieldErrors();
    setError("");
    setNote("");
    setBusy(true);
    try {
      const state = await invoke("account_logout");
      render(state);
      await syncRemembered();
      setNote("已退出登录");
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }

  function pickMode(next) {
    if (collapsed) {
      setMode(next, { animate: false });
      setCollapsed(false);
      return;
    }
    if (mode === next) {
      setCollapsed(true);
      return;
    }
    setMode(next);
  }

  tabLogin.addEventListener("click", () => pickMode("login"));
  tabRegister.addEventListener("click", () => pickMode("register"));
  tabReset.addEventListener("click", () => pickMode("reset"));
  forgotButton.addEventListener("click", () => {
    resetEmail.value = loginEmail.value.trim();
    pickMode("reset");
  });
  loginSubmit.addEventListener("click", () => void login());
  registerSend.addEventListener("click", () => void sendCode());
  registerSubmit.addEventListener("click", () => void verify());
  resetSend.addEventListener("click", () => void sendResetCode());
  resetSubmit.addEventListener("click", () => void submitReset());
  usernameToggle.addEventListener("click", () => {
    usernameForm.hidden = !usernameForm.hidden;
    if (!usernameForm.hidden) {
      changeForm.hidden = true;
      usernameInput.value = "";
      clearFieldErrors();
      setError("");
      setNote("");
      usernameInput.focus();
    }
  });
  usernameSubmit.addEventListener("click", () => void changeUsername());
  usernameInput.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && !event.isComposing) {
      event.preventDefault();
      void changeUsername();
    }
  });
  changeToggle.addEventListener("click", () => {
    changeForm.hidden = !changeForm.hidden;
    if (!changeForm.hidden) usernameForm.hidden = true;
    clearFieldErrors();
    setError("");
    setNote("");
    if (!changeForm.hidden) changeOld.focus();
  });
  changeSubmit.addEventListener("click", () => void changePassword());
  rememberCheckbox?.addEventListener("change", async () => {
    const email = loginEmail.value.trim();
    const password = loginPassword.value;
    if (!email) return;
    if (rememberCheckbox.checked) {
      if (!password) {
        rememberCheckbox.checked = false;
        return;
      }
      savedAccounts = (await invoke("remember_account", { email, password }).catch(() => savedAccounts)) ?? savedAccounts;
    } else {
      await invoke("record_account", { email }).catch(() => {});
    }
    renderSwitcher();
  });
  switchButton?.addEventListener("click", (event) => {
    event.stopPropagation();
    if (switcherEl) {
      closeSwitcher();
      return;
    }
    openSwitcher();
  });
  refreshButton.addEventListener("click", () => void refresh());
  logoutButton.addEventListener("click", () => void logout());
  knowledgeButton?.addEventListener("click", () => onOpenKnowledge?.());

  for (const input of [loginEmail, loginPassword]) {
    input.addEventListener("keydown", (event) => {
      if (event.key === "Enter" && !event.isComposing) {
        event.preventDefault();
        void login();
      }
    });
  }
  for (const input of [registerPassword, registerCode]) {
    input.addEventListener("keydown", (event) => {
      if (event.key === "Enter" && !event.isComposing) {
        event.preventDefault();
        if (input === registerPassword) void sendCode();
        else void verify();
      }
    });
  }
  for (const input of [resetCode, resetPassword]) {
    input.addEventListener("keydown", (event) => {
      if (event.key === "Enter" && !event.isComposing) {
        event.preventDefault();
        void submitReset();
      }
    });
  }
  resetEmail.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && !event.isComposing) {
      event.preventDefault();
      void sendResetCode();
    }
  });
  for (const input of [changeOld, changeNew, changeConfirm]) {
    input.addEventListener("keydown", (event) => {
      if (event.key === "Enter" && !event.isComposing) {
        event.preventDefault();
        void changePassword();
      }
    });
  }

  new MutationObserver(() => {
    if (!view.hidden) void refresh({ quiet: true });
  }).observe(view, { attributes: true, attributeFilter: ["hidden"] });

  function openLogin() {
    setMode("login", { animate: false });
    setCollapsed(false, { animate: false });
    clearFieldErrors();
    setError("");
    setNote("");
    requestAnimationFrame(() => {
      loginEmail.focus();
      const section = document.querySelector("#account-section");
      section?.scrollIntoView({ block: "start", behavior: "smooth" });
    });
  }

  void syncRemembered().then(() => load());
  return { openLogin };
}
