/// 翻译页用的语言清单、领域清单，以及「自动检测」的方向判断。
/// 都是纯数据或纯函数，和视图状态无关。

export const LANGUAGES = [
  { code: "auto", label: "自动检测" },
  { code: "zh-CN", label: "中文（简体）" },
  { code: "zh-TW", label: "中文（繁体）" },
  { code: "en", label: "英语" },
  { code: "ja", label: "日语" },
  { code: "ko", label: "韩语" },
  { code: "fr", label: "法语" },
  { code: "de", label: "德语" },
  { code: "ru", label: "俄语" },
  { code: "es", label: "西班牙语" },
];

export const DOMAINS = [
  { code: "general", label: "通用" },
  { code: "tech", label: "技术" },
  { code: "medical", label: "医学" },
  { code: "legal", label: "法律" },
  { code: "literary", label: "文学" },
];

/// 术语表：一行「原文 = 译文」，存 localStorage，翻译时整段拼进提示词。

export function labelOf(list, code) {
  return list.find((item) => item.code === code)?.label ?? code;
}

/// 粗判输入是中文还是英文。够用就行——翻译方向本来就是给用户省一次点击的，
/// 判错了切一下语言对也很快。
export function detectScript(text) {
  const cjk = (text.match(/[\u3400-\u9fff]/g) ?? []).length;
  const latin = (text.match(/[a-zA-Z]/g) ?? []).length;
  if (cjk === 0 && latin === 0) return null;
  return cjk >= latin ? "zh" : "en";
}

/// 源语言是「自动检测」时，目标语言要是和输入撞了，就翻到另一边去。
/// 中文进 → 英文出，英文进 → 中文出。
///
/// 只有图片没有文字时判断不了方向，返回空串让后端去处理：
/// 那边会让模型自己看内容决定翻成中文还是英文。
export function resolveDirection(text, source, target) {
  if (source !== "auto") return target;
  const script = detectScript(text);
  if (!script) return text.trim() ? target : "";
  const targetIsChinese = target.startsWith("zh");
  if (script === "zh" && targetIsChinese) return "en";
  if (script === "en" && target === "en") return "zh-CN";
  return target;
}
