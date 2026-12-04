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

  constructor(options) {
    super(options);
    this.#errorLabel = document.querySelector("#shortcut-error");
    const buttons = [...document.querySelectorAll(".shortcut-key[data-action]")];
    const elements = Object.fromEntries(buttons.map((item) => [item.dataset.action, item]));
    this.#group = new ShortcutGroup({
      elements,
      // 别在这里编造默认值：后端读盘要一次异步往返，先填"未设置"更诚实，
      // 否则界面会先闪出一组并不存在的快捷键，看起来像是被重置了。
      config: { toggle: "", newChat: "", history: "", translate: "" },
      onApply: (next) => this.#applyShortcuts(next),
      onRecordingChange: (recording) => this.#setRecording(recording),
    });
    this.toggleButton.addEventListener("click", () => this.manager.toggle(this));
    document.querySelector("#settings-back").addEventListener("click", () => this.manager.close(this));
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
  }

  async #loadAutostart() {
    if (!this.#autostartToggle) return;

    // 调试版不提供这个开关：
    //   1. 它跑的是 target/debug/nibchat.exe，路径会被重编译覆盖
    //   2. 它依赖本地的 vite 开发服务器，开机时并没有在跑，起来也是白屏
    //   3. 插件在调试模式下 isEnabled() 还会误报 true，界面和实际对不上
    // 所以直接禁用，并说明原因，免得点半天没反应。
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
      return await invoke("update_shortcut", next);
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
