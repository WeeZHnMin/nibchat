import { startScreenCapture } from "./screen-capture";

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

/// 截图（原生覆盖层框选）。Esc/右键取消时返回 null。
/// excludeMain 省略时用后端保存的勾选状态。
export function captureScreenshot(excludeMain) {
  return startScreenCapture(excludeMain);
}
