/// 术语表：一行「原文 = 译文」，存 localStorage，翻译时整段拼进提示词。

export const terms = {
  key: "nibchat.translate.terms",

  raw() {
    try {
      return localStorage.getItem(this.key) ?? "";
    } catch {
      return "";
    }
  },

  entries() {
    return this.raw()
      .split("\n")
      .map((line) => {
        const [source, target] = line.split("=").map((part) => part.trim());
        return source && target ? { source, target } : null;
      })
      .filter(Boolean);
  },

  save(text) {
    try {
      localStorage.setItem(this.key, text);
    } catch {
      // 存不住就只在本次翻译生效，不影响主流程。
    }
  },

  clear() {
    try {
      localStorage.removeItem(this.key);
    } catch {
      /* ignore */
    }
  },
};
