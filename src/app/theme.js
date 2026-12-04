import { getCurrentWindow } from "@tauri-apps/api/window";

/// 让界面跟随系统深浅色。
///
/// 只靠 CSS 的 `prefers-color-scheme` 不够：WebView2 在 Tauri 窗口里
/// 默认会把它报成 light（窗口透明 + 无边框时尤其明显），所以系统切到
/// 暗色后界面一动不动。
///
/// 这里显式把窗口主题设为「跟随系统」，再把真实主题写到 `<html data-theme>`。
/// CSS 侧同时认 `prefers-color-scheme` 和 `[data-theme]`，两条路都能生效。
export async function initTheme() {
  if (!window.__TAURI_INTERNALS__) return;

  const root = document.documentElement;
  const apply = (theme) => {
    // 留空表示「未知」，交给 CSS 的媒体查询自己判断。
    if (theme === "dark" || theme === "light") root.dataset.theme = theme;
    else delete root.dataset.theme;
  };

  try {
    const win = getCurrentWindow();
    // null = 跟随系统。不显式设一次的话，某些环境下会一直停在 light。
    await win.setTheme(null);
    apply(await win.theme());
    await win.onThemeChanged(({ payload }) => apply(payload));
  } catch {
    // 拿不到就维持 CSS 媒体查询的默认行为。
  }
}
