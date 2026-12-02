import { invoke } from "@tauri-apps/api/core";

/// 复制文本到剪贴板。
///
/// 优先走主进程：WebView2 里 `navigator.clipboard.writeText` 要求 document
/// 处于焦点状态，从自定义右键菜单触发时经常抛 NotAllowedError 且静默失败。
export async function copyText(text) {
  if (!text) return;

  try {
    await invoke("copy_text_to_clipboard", { text });
    return;
  } catch {
    // 非 Tauri 环境（浏览器里调试）继续走下面的回退。
  }

  if (navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(text);
      return;
    } catch {
      // 同样可能因为焦点问题失败，落到 execCommand。
    }
  }

  const textarea = document.createElement("textarea");
  textarea.value = text;
  textarea.style.position = "fixed";
  textarea.style.opacity = "0";
  document.body.append(textarea);
  textarea.select();
  document.execCommand("copy");
  textarea.remove();
}
