/**
 * 当前生效的协议：`openai` 或 `doubao`。
 *
 * 真相一直存在后端配置里；这里只做一层内存缓存，方便同步读取（例如界面要不要
 * 换成别的按钮）。每轮发消息前都会 `refreshProtocol()` 重新拉一次，所以用户在
 * 设置里切换后立刻生效，不需要重启。
 */
import { invoke } from "@tauri-apps/api/core";

let current = "openai";

export function getProtocol() {
  return current;
}

export function setProtocol(next) {
  current = next === "doubao" ? "doubao" : "openai";
}

export function isDoubao() {
  return current === "doubao";
}

/** 从后端读一次协议。非 Tauri 环境（浏览器预览）静默退回 openai。 */
export async function refreshProtocol() {
  try {
    const view = await invoke("get_model_config");
    setProtocol(view?.protocol);
  } catch {
    setProtocol("openai");
  }
  return current;
}
