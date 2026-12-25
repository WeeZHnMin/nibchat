import { invoke } from "@tauri-apps/api/core";
import { ShortcutGroup } from "../ui/shortcut-recorder";
import { PanelView } from "../app/views";
import { disable as disableAutostart, enable as enableAutostart, isEnabled as isAutostartEnabled } from "@tauri-apps/plugin-autostart";

export class SettingsView extends PanelView {
  #group;
  #errorLabel;
  #suspended = false;
  #autostartToggle;
  #autostartError;
  #memoryEls = null;
  #memoryLoading = false;

  constructor(options) {
    super(options);
    this.#errorLabel = document.querySelector("#shortcut-error");
    const buttons = [...document.querySelectorAll(".shortcut-key[data-action]")];
    const elements = Object.fromEntries(buttons.map((item) => [item.dataset.action, item]));
    this.#group = new ShortcutGroup({
      elements,
      // 别在这里编造默认值：后端读盘要一次异步往返，先填"未设置"更诚实，
      // 否则界面会先闪出一组并不存在的快捷键，看起来像是被重置了。
      config: { toggle: "", newChat: "", history: "", translate: "", screenshot: "" },
      onApply: (next) => this.#applyShortcuts(next),
      onRecordingChange: (recording) => this.#setRecording(recording),
    });
    this.toggleButton.addEventListener("click", () => this.manager.toggle(this));
    document.querySelector("#settings-back").addEventListener("click", () => this.manager.close(this));
    // 截图只在 Windows 上实现：其它平台把这一行藏起来。
    void invoke("get_capture_config")
      .then((config) => {
        if (config?.supported) return;
        document
          .querySelectorAll('.setting-row[data-action="screenshot"]')
          .forEach((row) => row.remove());
      })
      .catch(() => {});

    void invoke("get_shortcuts")
      .then((saved) => this.#group.apply(saved))
      .catch((error) => {
        this.#errorLabel.textContent = `读取快捷键失败：${error}`;
        this.#errorLabel.hidden = false;
      });

    this.#autostartToggle = document.querySelector("#autostart-toggle");
    this.#autostartError = document.querySelector("#autostart-error");
    this.#autostartToggle?.addEventListener("change", () => this.#applyAutostart());
    void this.#loadAutostart();

    this.#memoryEls = {
      total: document.querySelector("#memory-total-value"),
      main: document.querySelector("#memory-main-value"),
      webview: document.querySelector("#memory-webview-value"),
      barMain: document.querySelector("#memory-bar-main"),
      barWebview: document.querySelector("#memory-bar-webview"),
      hint: document.querySelector("#memory-hint"),
      refresh: document.querySelector("#memory-refresh"),
    };
    this.#memoryEls.refresh?.addEventListener("click", () => void this.#loadMemory());
    this.#initFolds();
    this.#loadVersion();
  }

  async #loadVersion() {
    const label = document.querySelector("#app-version");
    if (!label) return;
    try {
      const { getVersion } = await import("@tauri-apps/api/app");
      const version = await getVersion();
      if (version) label.textContent = `v${version}`;
    } catch {
      label.textContent = "—";
    }
  }

  #initFolds() {
    const view = this.element;
    const reduceMotion = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
    const folds = [...view.querySelectorAll("details.settings-fold")];
    const ANIM_MS = 200;

    for (const fold of folds) {
      const summary = fold.querySelector("summary");
      const body = fold.querySelector(".settings-fold-body");
      if (!summary || !body) continue;
      const group = folds;
      body.style.height = fold.open ? "auto" : "0px";
      body.style.opacity = fold.open ? "1" : "0";
      body.style.marginTop = fold.open ? "" : "0px";
      summary.addEventListener("click", (event) => {
        if (reduceMotion) return;
        event.preventDefault();
        if (fold.dataset.animating === "1") return;
        if (fold.open) {
          this.#animateFold(fold, body, false, ANIM_MS);
        } else {
          for (const other of group) {
            if (other === fold || !other.open || other.dataset.animating === "1") continue;
            const otherBody = other.querySelector(".settings-fold-body");
            if (otherBody) this.#animateFold(other, otherBody, false, ANIM_MS);
          }
          this.#animateFold(fold, body, true, ANIM_MS);
        }
      });
    }
  }

  #animateFold(fold, body, opening, ms) {
    const startHeight = opening ? 0 : body.getBoundingClientRect().height;
    const startMargin = opening ? 0 : (parseFloat(getComputedStyle(body).marginTop) || 0);
    const startOpacity = opening ? 0 : (parseFloat(getComputedStyle(body).opacity) || 1);

    if (opening) {
      fold.open = true;
      body.style.height = "auto";
      body.style.marginTop = "";
      body.style.opacity = "1";
      var targetHeight = body.getBoundingClientRect().height;
      var targetMargin = parseFloat(getComputedStyle(body).marginTop) || 0;
    }

    fold.dataset.animating = "1";
    body.style.transition = "none";
    body.style.height = `${startHeight}px`;
    body.style.marginTop = `${startMargin}px`;
    body.style.opacity = String(startOpacity);
    void body.offsetHeight;

    const endHeight = opening ? targetHeight : 0;
    const endMargin = opening ? targetMargin : 0;
    const endOpacity = opening ? 1 : 0;

    body.style.transition = `height ${ms}ms cubic-bezier(0.22, 0.61, 0.36, 1), margin-top ${ms}ms cubic-bezier(0.22, 0.61, 0.36, 1), opacity ${ms}ms ease`;
    requestAnimationFrame(() => {
      body.style.height = `${endHeight}px`;
      body.style.marginTop = `${endMargin}px`;
      body.style.opacity = String(endOpacity);
    });

    const finish = () => {
      if (fold.dataset.animating !== "1") return;
      delete fold.dataset.animating;
      body.style.transition = "";
      if (opening) {
        body.style.height = "auto";
        body.style.marginTop = "";
        body.style.opacity = "1";
      } else {
        fold.open = false;
        body.style.height = "0px";
        body.style.marginTop = "0px";
        body.style.opacity = "0";
      }
    };
    const onEnd = (event) => {
      if (event.target !== body || event.propertyName !== "height") return;
      body.removeEventListener("transitionend", onEnd);
      clearTimeout(timer);
      finish();
    };
    body.addEventListener("transitionend", onEnd);
    const timer = setTimeout(() => {
      body.removeEventListener("transitionend", onEnd);
      finish();
    }, ms + 80);
  }

  async #loadMemory() {
    const els = this.#memoryEls;
    if (!els?.total || this.#memoryLoading) return;
    this.#memoryLoading = true;
    els.refresh?.classList.add("is-loading");
    try {
      const usage = await invoke("process_memory");
      const total = Number(usage.totalMb) || 0;
      const main = Number(usage.mainMb) || 0;
      const webview = Number(usage.webviewMb) || 0;
      els.total.textContent = `${formatMb(total)} MB`;
      els.main.textContent = `${formatMb(main)} MB`;
      els.webview.textContent = `${formatMb(webview)} MB`;
      const denom = total > 0 ? total : 1;
      els.barMain.style.width = `${(main / denom) * 100}%`;
      els.barWebview.style.width = `${(webview / denom) * 100}%`;
      els.hint.textContent = `界面 ${usage.webviewCount} 个进程 · 点击右上角刷新`;
    } catch (error) {
      els.hint.textContent = `读取失败：${error}`;
    } finally {
      this.#memoryLoading = false;
      els.refresh?.classList.remove("is-loading");
    }
  }

  async #loadAutostart() {
    if (!this.#autostartToggle) return;

    // 调试版不提供这个开关：exe 在 target/debug 下，重编译就失效；依赖
    // 本地 vite 服务器，开机时没在跑；插件的 isEnabled() 还会误报 true。
    if (import.meta.env?.DEV) {
      this.#autostartToggle.checked = false;
      this.#autostartToggle.disabled = true;
      this.#autostartError.textContent = "调试版不写入开机启动；打包后的版本才有这个能力。";
      this.#autostartError.hidden = false;
      return;
    }

    try {
      this.#autostartToggle.checked = await isAutostartEnabled();
      this.#autostartError.hidden = true;
    } catch (error) {
      this.#autostartToggle.checked = false;
      this.#autostartToggle.disabled = true;
      this.#autostartError.textContent = `开机启动不可用：${error}`;
      this.#autostartError.hidden = false;
    }
  }

  async #applyAutostart() {
    if (!this.#autostartToggle) return;
    const next = this.#autostartToggle.checked;
    this.#autostartToggle.disabled = true;
    try {
      if (next) await enableAutostart();
      else await disableAutostart();
      this.#autostartError.hidden = true;
    } catch (error) {
      // 设置失败就把勾选拨回去，别让界面显示一个没生效的状态。
      this.#autostartToggle.checked = !next;
      this.#autostartError.textContent = `设置失败：${error}`;
      this.#autostartError.hidden = false;
    } finally {
      this.#autostartToggle.disabled = false;
    }
  }

  activate() {
    this.toggleButton.title = "返回聊天";
    super.activate();
    void this.#loadMemory();
  }

  deactivate() {
    this.toggleButton.title = "设置";
    this.#setRecording(false);
    super.deactivate();
  }

  handleKeyDown(event) {
    if (!this.#group.isRecording) return false;
    event.stopPropagation();
    this.#group.handleEvent(event);
    return true;
  }

  async #applyShortcuts(next) {
    this.#errorLabel.hidden = true;
    try {
      const saved = await invoke("update_shortcut", next);
      // 窗口内快捷键（新建对话 / 查看历史）不走全局热键，这里要把新值同步过去。
      window.dispatchEvent(new CustomEvent("nibchat:local-shortcuts", { detail: saved }));
      return saved;
    } catch (error) {
      this.#errorLabel.textContent = String(error);
      this.#errorLabel.hidden = false;
      throw error;
    }
  }

  #setRecording(recording) {
    if (this.#suspended === recording) return;
    this.#suspended = recording;
    void invoke("set_shortcuts_suspended", { suspended: recording }).catch((error) =>
      console.error("Unable to toggle global shortcuts:", error),
    );
  }
}

function formatMb(value) {
  if (!Number.isFinite(value) || value <= 0) return "0";
  return value >= 100 ? String(Math.round(value)) : value.toFixed(1).replace(/\.0$/, "");
}

export function initSettings(manager) {
  return new SettingsView({
    name: "settings",
    manager,
    element: document.querySelector("#settings-view"),
    toggleButton: document.querySelector("#settings-button"),
    initialFocus: document.querySelector("#settings-back"),

    returnFocus: document.querySelector("#message-input"),
  });
}
