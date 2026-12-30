# NibChat — 开发约定

## 代码风格（强制）

1. **默认不写注释**，99% 的情况都不写。只有真正需要解释「为什么这么做」的特殊情况才写，且只写那一句。
2. **不要留调试代码。** 提交前清掉 `eprintln!`（除真正的失败提示）、`console.log`、临时命令。
3. **不要在提交信息里加 AI 署名**（`Co-Authored-By` 之类）。正文结束就停。

## 发布与官网下载（强制）

官网 `website/index.html` 的下载按钮指向 `https://github.com/WeeZHnMin/nibchat/releases/latest/download/<固定文件名>`，不依赖 API（匿名调用会被限流返回 403）。

因此 `.github/workflows/release.yml` 每次发布必须同时上传固定文件名的副本（与带版本号的正本一起）：

- `NibChat_windows_x64_setup.exe`
- `NibChat_windows_x64_portable.zip`
- `NibChat_universal.dmg`

**GitHub Actions 发布新版本时不允许再发布 MSI 安装包**（`tauri.conf.json` 的 bundle targets 只保留 `nsis`，workflow 不得构建或上传 `.msi`；Windows 只发 `NibChat_windows_x64_setup.exe` 与 `NibChat_windows_x64_portable.zip`）。改发布流程时不要删掉这些「复制固定文件名」的步骤，也不要改官网链接里的固定文件名，除非同步改三处（workflow 的复制步骤、workflow 的 `files:` 列表、`website/index.html` 的对应 `href`）。

## 官网内容同步（强制）

每次发布新版本（打 tag / 触发 release）时，必须同步更新 `website/index.html`，至少包括：

- 版本号（首页主图 `.date` 的 `vX.Y.Z`，以及 JSON-LD 里的 `softwareVersion`）
- 新功能的文案 / 截图：截图放进 `website/screenshots/`，页面引用用相对路径（如 `screenshots/chat.png`），**不要用 CDN 加速链接**
- 下载按钮仍指向 `releases/latest/download/<固定文件名>`，无需改为带版本号的链接

`website/` 下所有 HTML 里的图片一律使用相对路径（`screenshots/...`、`images/...`），包括 OG / Twitter / JSON-LD 里的截图字段；禁止再引入 `cdn.jsdelivr.net` 等 CDN 图片地址或站点域名的绝对图片地址。

## 官网线上发布（强制，花生壳托管）

官网线上地址是 `https://gicp.fun/s/aa8cw2`（花生壳 file-hosting，资源 ID `1798123192910572558`，永久有效、无口令），内容来自仓库 `website/` 目录。

**每次修改 `website/`（尤其是 `website/index.html`）并推送到远程后，必须同步更新到花生壳，否则线上还是旧页面。**

发布时要把**整个 `website` 文件夹**（`index.html`、`screenshots/`、`images/`、`blog/`、`.nojekyll` 等全部文件，保持目录结构）一起上传，不能只传 `website/index.html` 单个文件，否则截图、背景图等静态资源会缺失或还是旧图。

`hsk-cli file-hosting update` 不支持直接传目录（会报「不支持的文件类型：(无扩展名)」），必须先打包成 zip 再更新：

```powershell
# 1) 把整个 website 文件夹全部内容（含隐藏文件 .nojekyll，index.html 在 zip 根目录）打成 zip
Compress-Archive -Path "website\*" -DestinationPath "$env:TEMP\nibchat-docs-update.zip" -Force
# 确认 .nojekyll 等隐藏文件也在包里（如不在，手动加入后再压缩）

# 2) 用 zip 更新同一个资源（不要改 --resource-id，短链保持不变）
hsk-cli file-hosting update "$env:TEMP\nibchat-docs-update.zip" --resource-id 1798123192910572558 --yes --format json

# 3) 验证线上已生效（可稍等缓存刷新后重试）
curl.exe -s https://gicp.fun/s/aa8cw2/ -o "$env:TEMP\nibchat-live.html"
fc.exe /b "$env:TEMP\nibchat-live.html" "website\index.html"
```

- 首次发布（资源不存在时）才用 `hsk-cli file-hosting <website 目录>`；已有资源一律走上面的 zip 更新流程。
- 只更新 file-hosting 资源，不要动账号里的隧道映射等其他配置。
- 临时 zip 用完可删。

