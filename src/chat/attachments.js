import { invoke } from "@tauri-apps/api/core";

const MAX_ATTACHMENT_BYTES = 32 * 1024 * 1024;

async function fileToBase64(file) {
  const buffer = await file.arrayBuffer();
  let binary = "";
  const bytes = new Uint8Array(buffer);
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(binary);
}

/// 把浏览器 File 转成对话里用的 attachment part。图片带 base64，其它文件落盘。
export async function buildAttachmentPart(file) {
  const isImage = file.type.startsWith("image/");
  const part = {
    type: isImage ? "image" : "file",
    name: file.name,
    mime: file.type,
    size: file.size,
  };
  if (file.size > MAX_ATTACHMENT_BYTES) {
    part.tooLarge = true;
    part.text = `【附件：${file.name}】\n（文件 ${(file.size / 1024 / 1024).toFixed(1)} MB，超过 ${
      MAX_ATTACHMENT_BYTES / 1024 / 1024
    } MB 上限，未保存）`;
    return part;
  }
  const data = await fileToBase64(file);
  if (isImage) {
    part.data = data;
  } else {
    try {
      part.path = await invoke("save_attachment", { name: file.name, data });
    } catch (error) {
      console.error("[附件] 保存失败:", error);
      part.uploadError = String(error);
    }
  }
  return part;
}
