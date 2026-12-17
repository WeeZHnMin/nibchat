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

export function labelOf(list, code) {
  return list.find((item) => item.code === code)?.label ?? code;
}

/// 粗判输入是中文还是外文。够用就行——翻译方向本来就是给用户省一次点击的，
/// 判错了切一下语言对也很快。汉字按字数算、拉丁字母按单词数算，
/// 中文里夹英文缩写或 Ctrl/ms 之类的词仍然判为中文。
export function detectScript(text) {
  const cjk = (text.match(/[\u3400-\u9fff]/g) ?? []).length;
  const latin = (text.match(/[A-Za-z]+/g) ?? []).length;
  if (cjk === 0 && latin === 0) return null;
  return cjk >= latin ? "zh" : "en";
}

/// 目标语言是「自动检测」时按输入语种决定方向：外文 → 中文，中文 → 英文。
/// 用户手选了目标语言就照他选的，不再自动判断。
///
/// 只有图片没有文字时判断不了语种，返回空串交给后端：
/// 那边会让模型自己看内容决定翻成中文还是英文。
export function resolveDirection(text, target) {
  if (target !== "auto") return target;
  const script = detectScript(text);
  if (!script) return text.trim() ? "zh-CN" : "";
  return script === "zh" ? "en" : "zh-CN";
}
