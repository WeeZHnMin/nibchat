# NibChat

**轻量 AI 智能体——不用 API Key，扫码登录网页版豆包就能用。**

[![release](https://img.shields.io/github/v/release/WeeZHnMin/nibchat?color=7ee0b8&label=最新版本)](https://github.com/WeeZHnMin/nibchat/releases)
[![build](https://github.com/WeeZHnMin/nibchat/actions/workflows/release.yml/badge.svg)](https://github.com/WeeZHnMin/nibchat/actions/workflows/release.yml)
[![platform](https://img.shields.io/badge/平台-Windows%20%7C%20macOS-8b9dff)](#下载)
[![license](https://img.shields.io/badge/许可-MIT-green)](LICENSE)

[**下载安装包**](https://github.com/WeeZHnMin/nibchat/releases) ·
[官网介绍](https://weezhnmin.github.io/nibchat/) ·
[常见问题](https://weezhnmin.github.io/nibchat/#faq)

> 安装包 ~10 MB。没有 Electron，没有打包浏览器内核，没有前端框架——界面是原生 JavaScript，后端是 Rust。

## 两个核心能力

### ① 接入网页版豆包，不用 API Key

扫码登录一次，豆包就能在你本机读文件、搜代码、改文件、跑命令。

**不依赖 Playwright / Puppeteer**：登录那一步只借系统已有的 Chrome 或 Edge 打开一个窗口（走 CDP，脚本零 npm 依赖）；之后每次请求都由 Rust 直接构造并签名、自己解析流式响应，安装包里没有浏览器内核。

- 快速 / 专家两档，专家模式的思考过程独立渲染，不会混进正式回答
- 联网搜索的引用渲染成「参考来源」卡片，可点击、随消息存进本地
- 流式增量按帧合并渲染，长文根据单帧渲染耗时自动调节刷新频率
- 切去 OpenAI 聊几轮再切回来，错过的对话会自动补给它

![检查豆包登录](website/screenshots/豆包登录功能.png)

### ② 任意 OpenAI 兼容接口 + 19 个内置工具

DeepSeek、Ollama、自建网关都行，密钥只存在本机。只读工具（读文件、搜代码、解析 PDF）直接执行；写文件、删除、执行命令每次都要你确认。

![聊天界面](website/screenshots/chat.png)

## 特性

- **任意 OpenAI 兼容接口**：DeepSeek、Ollama、本地网关都行，密钥只存在本机
- **工具调用**：内置 `shell` 服务，可执行 PowerShell、读写文件、搜索内容
- **联网搜索与网页抓取**：内置 `web_search` / `web_fetch`（多引擎聚合，无需 API Key）与 `web_map` / `web_crawl`（经服务器转发的 Firecrawl 抓取网页与整站内容）
- **MCP 协议**：可接入任意 stdio MCP 服务，也能让模型自己添加
- **附件解析**：拖入 PDF / Excel / Word / 文本，模型按需读取
- **翻译页**：中英双向自动判断（外文→中文、中文→英文），支持贴图、领域，独立模型配置，历史落库
- **生成图片与音乐**：豆包技能，图片可选 5 种 Seedream 模型，音频落盘后可离线播放
- **流式渲染**：Markdown、KaTeX 公式、代码高亮、表格、图片、引用
- **生成中可插话**：回复未写完时也能发消息，插在下一段正文之前
- **本地历史**：SQLite 保存会话，重启后接着聊
- **深浅色主题**：跟随系统

![设置界面](website/screenshots/settings.png)

<details>
<summary>暗色主题</summary>

![暗色主题](website/screenshots/dark.png)

</details>

## 下载与启动

需要 Node 18+、Rust 工具链和 Tauri 的系统依赖。

PDF 解析依赖 `src-tauri/libs/pdfium.dll`（Windows x64，约 7.6 MB），已随仓库提供，打包时会自动带上。要换其他平台时，从 [pdfium-binaries](https://github.com/bblanchon/pdfium-binaries/releases/tag/chromium%2F8125) 下载对应版本，**build 号必须与 `pdfium-render` 绑定的版本一致**（当前 8125）。

```powershell
pnpm install
pnpm tauri dev      # 开发
pnpm tauri build    # 打包
```

## 模型配置

打开设置 → 模型 API，填接口地址、模型名和密钥。

| 项目 | 说明 |
| --- | --- |
| 服务商 | DeepSeek 或自定义（任何 OpenAI 兼容服务） |
| 接口地址 | 如 `https://api.deepseek.com/v1`、`http://localhost:11434/v1` |
| 模型 | 可点「获取列表」从 `/v1/models` 拉取 |
| API Key | 本地地址可留空；密钥不会写进聊天记录 |

「测试连接」会发一次最小请求验证地址和密钥，失败时显示服务端返回的具体原因。

**推理强度**：输入栏的「深度思考」按钮可切 关闭 / 低 / 中 / 高，按 OpenAI 的 `reasoning_effort` 字段发送，关闭时不发该字段。设置是全局持久化的。

## 翻译

点标题栏的「译」进翻译页。翻译不接第三方翻译 API——用的就是**当前协议的那个对话模型**，所以画质取决于你配的模型。

- **方向自动判断**：中文进 → 英文出，英文进 → 中文出。判断不了（比如只贴了图）就交给模型看内容决定
- **能翻图片**：`Ctrl+V` 直接贴，或点「图片」选文件，最多 4 张。纯图片也能翻，不是只做 OCR
- **领域**：通用 / 技术 / 医学 / 法律 / 文学，影响用词习惯
- **单词级翻译带音标**：整句整段不写，避免干扰
- **历史记录**：每次翻译都落库，独立一页，点一条能填回原文框

翻译的模型配置**和聊天室分开**：聊天切到 DeepSeek 不影响翻译，翻译也能单独指定模型和思考强度（跟随聊天室 / 关闭 / 低 / 中 / 高）。

![翻译页](website/screenshots/Translator.png)

## 生成图片与音乐

输入栏的「技能」菜单只在豆包协议下出现，目前两个：

| 技能 | 说明 |
| --- | --- |
| 图片生成 | 可选 Seedream 5.5 / 5.0 Pro / 5.0 Flash / 4.5 / 4.0，默认 5.0 Flash |
| 音乐生成 | 生成歌曲（词 + 曲 + 封面），落盘后本地播放，离线可听 |

生成的图片和音频都会**下载到本地再渲染**，界面上不出现 CDN 地址——那些链接带签名，几天后就会失效。图片下载失败时显示占位卡片，不会露一个加载不出的破图。


## 工具

内置 `shell` 服务，无需配置即可使用。

### 文件工具

| 工具 | 用途 |
| --- | --- |
| `read_file` | 读取文本文件，带行号 |
| `read_files` | 一次读取多个文件（最多 20 个），`paths` 支持通配符与目录；文本按行、PDF/Word/Excel 自动提取文字 |
| `write_file` | 整体写入或覆盖 |
| `edit_file` | 精确替换一段原文，要求唯一匹配 |
| `delete_files` | 删除文件，不可撤销 |
| `list_dir` | 列出目录内容 |
| `search` | 按关键字或正则搜索文件内容 |
| `workspace_info` | 查看当前工作目录和相关统计 |
| `read_binary_info` | 查看文件的真实类型和编码 |
| `read_document` | 解析 PDF / Excel / Word / 文本 |
| `extract_pdf_images` | 导出 PDF 里的内嵌图片 |
| `render_pdf_pages` | 把 PDF 指定页渲染成图片，用于看版式或扫描件 |
| `read_media_files` | 一次读最多 8 张图片，交给下一轮渲染 |

**工作目录**：相对路径默认基于设置里的工作目录（`<配置目录>/workspace/`），但**绝对路径和 `..` 上溯是允许的**——模型因此能读写整块磁盘。真正的边界在审批：读取类工具也要先问过你（见「工具执行权限」），破坏性操作更是每次都要确认。

### 命令工具

`run_command` 执行 PowerShell，`run_shell` 执行 cmd。未指定 `cwd` 时在工作目录下运行，结果末尾会回显实际执行位置。

### 联网工具

| 工具 | 用途 |
| --- | --- |
| `web_search` | 多引擎聚合搜索（Bing / DuckDuckGo / Yandex / 维基百科），无需 API Key，返回标题、链接和摘要 |
| `web_fetch` | 抓取一个公网 URL 的正文并转成纯文本，不能访问本机或内网地址 |
| `web_map` | 列出一个站点可抓取的 URL 列表（sitemap + 起始页） |
| `web_crawl` | 抓取一个网站的若干页面并返回每页 Markdown 正文（自动等待任务完成） |

搜索由 [Ratatoskr](https://github.com/haszerobyte/Ratatoskr) 库完成，直接编译进程序：结果按多引擎投票合并去重，带缓存和限速，不会对单个搜索引擎狂发请求。抓取带 SSRF 防护，只放行公网地址。

### 附件处理

拖入或选择文件后：

- **图片**：走多模态通道，模型直接看图
- **其他文件**：存到 `<工作目录>/uploads/`，消息里只带路径，模型需要时调 `read_document` 读取

支持的格式：

| 类型 | 支持情况 |
| --- | --- |
| txt / md / 代码 / `.cmd` / `.bat` | 完整支持，非 UTF-8 时按系统代码页解码 |
| Excel（xlsx / xls） | 完整支持，按工作表输出 |
| Word（docx） | 完整支持 |
| PDF | 文字层完整支持，含中文（GBK-EUC-H 等编码）；扫描件无文字层时会提示 |
| PPT | 不支持，请另存为 PDF |

> PDF 解析基于 PDFium（Chrome 同款引擎），中文 PDF 可正常提取。扫描版 PDF 没有文字层，需要先行 OCR 或截图后作为图片上传。

### MCP 服务

设置页可添加外部 MCP 服务，通过 stdio 启动。修改后点「保存并重连」，状态会显示工具数量和连接错误。

模型也可以通过 `add_mcp_server` / `remove_mcp_server` 自行添加和移除服务。

## 工具执行权限

输入栏的权限按钮控制工具调用是否需要确认：

| 模式 | 行为 |
| --- | --- |
| 每次询问 | 每个工具调用前都弹窗，读取类也不例外 |
| 会话内记住 | 本会话允许过的工具不再问 |
| 全部允许 | 直接执行，不再弹窗 |

**只有「全部允许」才跳过审批。** 前两档下所有工具都要先问过你——包括 `read_file`、`read_document` 这类只读工具。让读取类工具免确认等于给了一条静默执行的通道，所以没有开这个口子。

删除是唯一不可撤销的操作，确认框会列出完整路径并提示不可恢复。允许过之后可以选「删除不再询问」，此后同类删除直接执行——是否放开由你决定。

## 快捷键

设置页可自定义，默认：

| 快捷键 | 作用 |
| --- | --- |
| `Alt+Shift+L` | 显示 / 隐藏窗口 |
| `Alt+Shift+N` | 新建对话 |
| `Alt+Shift+H` | 查看历史 |
| （未绑定） | 打开翻译页 |

全局生效，窗口在后台或托盘时同样可用。

翻译页那个默认留空是故意的——它按开关用（开着就收起），容易和其他软件的快捷键撞车，留给用户自己设。

## 托盘

左键切换窗口显示，右键菜单提供显示、隐藏、退出。关闭窗口默认隐藏到托盘而非退出。

## 数据位置

配置目录默认是 `%USERPROFILE%\NibChat\`（Windows）或 `~/NibChat/`（macOS）：

| 文件 | 内容 |
| --- | --- |
| `history.db` | 会话、消息、翻译历史 |
| `models.json` | 模型配置（含密钥） |
| `translate.json` | 翻译页独立使用的模型配置 |
| `permissions.json` | 工具授权偏好 |
| `shortcuts.json` | 快捷键 |
| `mcp.json` | MCP 服务列表 |
| `doubao_identity.json` | 豆包登录态（Cookie） |
| `workspace.txt` | 当前工作目录 |
| `workspaces.json` | 用过的目录历史 |
| `workspace/` | 默认工作目录 |
| `workspace/uploads/` | 下载的附件、生成的图片和音频 |

用 `NIBCHAT_CONFIG_DIR` 环境变量可覆盖整个配置目录。从旧名 `LiteChat` 升级时会自动搬一次。

## 项目结构

```text
src/                       前端
├── app/                   外壳、视图框架、图标
├── chat/                  消息渲染（render.js）、流式回复、输入框、历史
├── render/                Markdown / 代码高亮 / 媒体卡片
├── settings/              设置页各分区
├── translate/             翻译页、语言表、翻译历史
├── ui/                    右键菜单、快捷键录制、格式化工具
└── styles/                样式

src-tauri/src/             后端
├── agent/                 模型调用
│   ├── chat · models · providers · permissions · projection · media
│   ├── doubao/            豆包协议（client / body / sse / upload / turn / risk / sign）
│   └── document/          文档读取（PDF / Word / Excel / 纯文本）
├── feature/               独立功能：会话标题、翻译、翻译配置
├── app/                   Tauri 应用层：窗口、托盘、快捷键、存储、剪贴板
├── tools/mcp/             文件工具、命令工具、MCP 客户端、附件落盘
└── tools/web.rs           联网搜索与网页抓取（ratatoskr + Firecrawl）
```

分层是单向的：`feature` → `agent` → `app`（基础设施）→ `tools`。`app/paths.rs` 是所有路径和系统查找的唯一入口，`ui/format.js` 是所有格式化函数的唯一入口。

详见 [src/README.md](src/README.md)。

## 安全说明

- 模型返回的 HTML 经 DOMPurify 清理，外部链接通过系统浏览器打开
- API 密钥只存在本机配置文件，不写入聊天记录，无法从页面读取
- **工具能访问工作目录之外的路径**（绝对路径和 `..` 上溯都允许），保护靠审批而不是路径限制——默认每档权限下每次调用都要问过你
- 发行版不带调试端口：CDP（9334）只在开发构建里开

## 已知限制

- **扫描版 PDF**：没有文字层，`read_document` 提不出内容。可以先用 `render_pdf_pages` 把那几页渲染成图片，模型就能看图
- **PPT**：不支持，另存为 PDF
- **PDF 内嵌图片**：`extract_pdf_images` 能导出，但复杂版式下顺序未必和原文一致

## 许可

NibChat 采用 **MIT License**（本地副本见 [LICENSE](LICENSE)）。

- ✅ 允许：任意使用、修改、分发、商用
- 保留版权声明与许可声明即可

> 豆包网页版相关能力（如启用）会使用你自己的豆包账号登录态，与 www.doubao.com 通讯。启用前请在设置页阅读首次使用提示。
