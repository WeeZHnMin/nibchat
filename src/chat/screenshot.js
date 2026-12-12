import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export function pixelsToFile({ pixels, width, height }, name) {
  const binary = atob(pixels);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) bytes[i] = binary.charCodeAt(i);

  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const context = canvas.getContext("2d");
  const image = context.createImageData(width, height);
  image.data.set(bytes);
  context.putImageData(image, 0, 0);

  return new Promise((resolve) => {
    canvas.toBlob((blob) => {
      resolve(blob ? new File([blob], name, { type: "image/png" }) : null);
    }, "image/png");
  });
}

// 截图走 Rust 侧常驻的全屏原生窗口：这里只发起请求、接结果、把像素转成 File。

let counter = 0;
/// 正在进行的截图。同一时间只允许一次：否则重复触发会留下永远等不到结果的监听器。
let inFlight = null;

/// 框选完成后返回 PNG 的 File；Esc/右键取消返回 null。
/// excludeMain 省略时走后端保存的勾选状态。
export function captureScreenshot(excludeMain) {
  if (inFlight) return inFlight;
  inFlight = captureOnce(excludeMain).finally(() => {
    inFlight = null;
  });
  return inFlight;
}

async function captureOnce(excludeMain) {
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

