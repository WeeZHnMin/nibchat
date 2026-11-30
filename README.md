# NibChat

**把你的电脑变成 AI 智能体——不用 API Key，扫码登录网页版豆包就能用。**

[![release](https://img.shields.io/github/v/release/WeeZHnMin/nibchat?color=7ee0b8&label=最新版本)](https://github.com/WeeZHnMin/nibchat/releases)
[![build](https://github.com/WeeZHnMin/nibchat/actions/workflows/release.yml/badge.svg)](https://github.com/WeeZHnMin/nibchat/actions/workflows/release.yml)
[![platform](https://img.shields.io/badge/平台-Windows%20%7C%20macOS-8b9dff)](#下载)
[![license](https://img.shields.io/badge/许可-PolyForm--NC%201.0.0-blue)](LICENSE)

[**下载安装包**](https://github.com/WeeZHnMin/nibchat/releases) ·
[官网介绍](https://weezhnmin.github.io/nibchat/) ·
[常见问题](https://weezhnmin.github.io/nibchat/#faq)

> 安装包 8 MB。没有 Electron，没有打包浏览器内核，没有前端框架——界面是原生 JavaScript，后端是 Rust。

## 两个核心能力

### ① 接入网页版豆包，不用 API Key

扫码登录一次，豆包就能在你本机读文件、搜代码、改文件、跑命令。

**不依赖 Playwright / Puppeteer**：登录那一步只借系统已有的 Chrome 或 Edge 打开一个窗口（走 CDP，脚本零 npm 依赖）；之后每次请求都由 Rust 直接构造并签名、自己解析流式响应，安装包里没有浏览器内核。

- 快速 / 专家两档，专家模式的思考过程独立渲染，不会混进正式回答
- 联网搜索的引用渲染成「参考来源」卡片，可点击、随消息存进本地
- 服务端一次给一大段，前端按 20ms/字 逐字吐出
- 切去 OpenAI 聊几轮再切回来，错过的对话会自动补给它

![检查豆包登录](docs/screenshots/豆包登录功能.png)

### ② 任意 OpenAI 兼容接口 + 13 个本地工具

DeepSeek、Ollama、自建网关都行，密钥只存在本机。只读工具（读文件、搜代码、解析 PDF）直接执行；写文件、删除、执行命令每次都要你确认。

![聊天界面](docs/screenshots/chat.png)

## 特性

- **任意 OpenAI 兼容接口**：DeepSeek、Ollama、本地网关都行，密钥只存在本机
- **工具调用**：内置 `shell` 服务，可执行 PowerShell、读写文件、搜索内容
- **MCP 协议**：可接入任意 stdio MCP 服务，也能让模型自己添加
- **附件解析**：拖入 PDF / Excel / Word / 文本，模型按需读取
- **流式渲染**：Markdown、KaTeX 公式、代码高亮、表格、图片、引用
- **生成中可插话**：回复未写完时也能发消息，插在下一段正文之前
- **本地历史**：SQLite 保存会话，重启后接着聊
- **深浅色主题**：跟随系统

![设置界面](docs/screenshots/settings.png)

<details>
<summary>暗色主题</summary>

![暗色主题](docs/screenshots/dark.png)

</details>

## 下载与启动

需要 Node 18+、Rust 工具链和 Tauri 的系统依赖。

PDF 解析依赖 `src-tauri/libs/pdfium.dll`（Windows x64，约 7.6 MB），已随仓库提供，打包时会自动带上。要换其他平台时，从 [pdfium-binaries](https://github.com/bblanchon/pdfium-binaries/releases/tag/chromium%2F8125) 下载对应版本，**build 号必须与 `pdfium-render` 绑定的版本一致**（当前 8125）。

```powershell
pnpm install
pnpm tauri dev      # 开发
pnpm tauri build    # 打包
```

访问 `?demo=1` 可加载一份不写入历史库的富消息演示。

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

## 工具

内置 `shell` 服务，无需配置即可使用。

### 文件工具

| 工具 | 用途 |
| --- | --- |
| `read_file` | 读取文本文件，带行号 |
| `write_file` | 整体写入或覆盖 |
| `edit_file` | 精确替换一段原文，要求唯一匹配 |
| `list_dir` | 列出目录内容 |
| `search` | 按关键字或正则搜索文件内容 |
| `read_document` | 解析 PDF / Excel / Word / 文本 |
| `read_binary_info` | 查看文件的真实类型和编码 |

**工作目录**：所有相对路径都基于设置里的工作目录，默认是 `.nibchat/workspace/`。工具无法访问该目录之外的文件。

### 命令工具

`run_command` 执行 PowerShell，`run_shell` 执行 cmd。未指定 `cwd` 时在工作目录下运行，结果末尾会回显实际执行位置。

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
| 每次询问 | 敏感操作前弹窗 |
| 会话内记住 | 本会话允许过的工具不再问 |
| 全部允许 | 直接执行 |

只读工具（`read_*`、`list_*`、`get_*`、`search*`）默认免确认。写文件、执行命令、删文件、增删 MCP 服务需要确认。

删除是唯一不可撤销的操作，确认框会列出完整路径并提示不可恢复。允许过之后可以选「删除不再询问」，此后同类删除直接执行——是否放开由你决定。真正的保护是工作目录边界：路径不能越界，工作目录本身删不掉。

## 快捷键

设置页可自定义，默认：

| 快捷键 | 作用 |
| --- | --- |
| `Alt+Shift+L` | 显示 / 隐藏窗口 |
| `Alt+Shift+N` | 新建对话 |
| `Alt+Shift+H` | 查看历史 |

全局生效，窗口在后台或托盘时同样可用。

## 托盘

左键切换窗口显示，右键菜单提供显示、隐藏、退出。关闭窗口默认隐藏到托盘而非退出。

## 数据位置

| 文件 | 内容 |
| --- | --- |
| `.nibchat/history.db` | 会话和消息 |
| `.nibchat/models.json` | 模型配置（含密钥） |
| `.nibchat/permissions.json` | 工具授权偏好 |
| `.nibchat/shortcuts.json` | 快捷键 |
| `.nibchat/workspace/` | 文件工具的默认工作目录 |
| `.nibchat/workspace/uploads/` | 上传的附件 |

用 `NIBCHAT_CONFIG_DIR` 环境变量可覆盖整个配置目录。

## 项目结构

```text
src/                     前端
├── app/                 外壳、视图框架、图标
├── chat/                消息渲染、流式回复、输入框、历史
├── render/              Markdown / 媒体卡片
├── settings/            设置页各分区
├── ui/                  右键菜单、快捷键录制
└── styles/              样式

src-tauri/               后端
└── src/
    ├── agent/           提供商、对话循环、消息投影、文档解析
    ├── app/             存储、路径、快捷键、托盘、剪贴板
    └── tools/mcp/       文件工具、命令工具、MCP 客户端、附件落盘
```

详见 [src/README.md](src/README.md)。

## 安全说明

- 模型返回的 HTML 经 DOMPurify 清理，外部链接通过系统浏览器打开
- API 密钥只存在本机配置文件，不写入聊天记录，无法从页面读取
- 文件工具被限制在工作目录内，路径穿越会被拒绝
- 执行命令和写文件默认需要确认

## 已知限制

- **扫描版 PDF**：没有文字层，无法提取。需要先 OCR 或截图后作为图片上传
- **PPT**：不支持
- **PDF 内嵌图片**：已能导出，但尚未在真实文档上充分验证

## 许可

NibChat 采用 **PolyForm Noncommercial License 1.0.0**（[原文](https://polyformproject.org/licenses/noncommercial/1.0.0)，本地副本见 [LICENSE](LICENSE)）。

- ✅ 允许：个人学习、研究、实验、修改、非商业组织（教育/科研/公益/政府）内部使用
- ❌ 禁止：任何商业用途（含公司生产环境、对外收费服务、集入商业产品）

> 豆包网页版相关能力（如启用）会使用你自己的豆包账号登录态，与 www.doubao.com 通讯。启用前请在设置页阅读首次使用提示。
