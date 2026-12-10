// 截图：Rust 侧常驻的全屏原生窗口负责框选，这里只发起请求、接结果。
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

let counter = 0;

/// 发起一次截图。用户在覆盖层里框选完成后返回 PNG 的 File；Esc/右键取消返回 null。
///
/// excludeMain 省略时走后端保存的勾选状态。
export async function startScreenCapture(excludeMain) {
  counter += 1;
  const purpose = `shot-${Date.now()}-${counter}`;

  let resolve;
  const result = new Promise((done) => {
    resolve = done;
  });

  // 先挂监听再发命令：覆盖层弹得很快，漏掉事件就会一直挂着。
  const stops = await Promise.all([
    listen("screenshot://done", async (event) => {
      const payload = event.payload ?? {};
      if (payload.purpose !== purpose) return;
      try {
        // 用 IPC 取字节，不走 asset 协议：打包后 CSP 会拦对 asset:// 的 fetch，
        // 而开发时没有这道 CSP，结果只有发行版读不到图。
        const bytes = await invoke("take_screenshot", { path: payload.path });
        const blob = new Blob([new Uint8Array(bytes)], { type: "image/png" });
        resolve(new File([blob], `screenshot-${Date.now()}.png`, { type: "image/png" }));
      } catch (error) {
        console.error("读取截图失败:", error);
        resolve(null);
      }
    }),
    listen("screenshot://cancelled", (event) => {
      const payload = event.payload ?? {};
      if (payload.purpose !== purpose) return;
      resolve(null);
    }),
  ]);

  try {
    await invoke("begin_screen_capture", {
      purpose,
      excludeMain: typeof excludeMain === "boolean" ? excludeMain : null,
    });
  } catch (error) {
    console.error("发起截图失败:", error);
    for (const stop of stops) stop();
    return null;
  }

  const file = await result;
  for (const stop of stops) stop();
  return file;
}
