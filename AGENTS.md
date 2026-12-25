# NibChat — 开发约定

## 代码风格（强制）

1. **默认不写注释**，99% 的情况都不写。只有真正需要解释「为什么这么做」的特殊情况才写，且只写那一句。
2. **不要留调试代码。** 提交前清掉 `eprintln!`（除真正的失败提示）、`console.log`、临时命令。
3. **不要在提交信息里加 AI 署名**（`Co-Authored-By` 之类）。正文结束就停。

## 发布与官网下载（强制）

官网 `docs/index.html` 的下载按钮指向 `https://github.com/WeeZHnMin/nibchat/releases/latest/download/<固定文件名>`，不依赖 API（匿名调用会被限流返回 403）。

因此 `.github/workflows/release.yml` 每次发布必须同时上传固定文件名的副本（与带版本号的正本一起）：

- `NibChat_windows_x64_setup.exe`
- `NibChat_windows_x64.msi`
- `NibChat_windows_x64_portable.zip`
- `NibChat_universal.dmg`

改发布流程时不要删掉这些「复制固定文件名」的步骤，也不要改官网链接里的固定文件名，除非同步改三处（workflow 的复制步骤、workflow 的 `files:` 列表、`docs/index.html` 的四个 `href`）。

## 官网内容同步（强制）

每次发布新版本（打 tag / 触发 release）时，必须同步更新 `docs/index.html`，至少包括：

- 版本号（首页主图 `.date` 的 `vX.Y.Z`，以及 JSON-LD 里的 `softwareVersion`）
- 新功能的文案 / 截图：截图放进 `docs/screenshots/`，页面引用用相对路径（如 `screenshots/chat.png`），**不要用 CDN 加速链接**
- 下载按钮仍指向 `releases/latest/download/<固定文件名>`，无需改为带版本号的链接

`docs/` 下所有 HTML 里的图片一律使用相对路径（`screenshots/...`、`images/...`），包括 OG / Twitter / JSON-LD 里的截图字段；禁止再引入 `cdn.jsdelivr.net` 等 CDN 图片地址或站点域名的绝对图片地址。

