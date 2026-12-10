// 截图：Rust 侧常驻的全屏原生窗口负责框选，这里只发起请求、接结果。
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

let counter = 0;

/// 发起一次截图。用户在覆盖层里框选完成后返回 PNG 的 File；Esc/右键取消返回 null。
///
/// excludeMain 省略时走后端设置里的开关；截图翻译快捷键那条路固定传 false。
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
        const response = await fetch(convertFileSrc(payload.path));
        const blob = await response.blob();
        resolve(new File([blob], `screenshot-${Date.now()}.png`, { type: "image/png" }));
      } catch (error) {
        console.error("读取截图失败:", error);
        resolve(null);
      } finally {
        void invoke("discard_screenshot", { path: payload.path }).catch(() => {});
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
