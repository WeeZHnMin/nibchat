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
