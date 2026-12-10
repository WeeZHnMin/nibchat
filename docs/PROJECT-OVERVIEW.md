# NibChat 项目全景梳理

> 生成时间：2026-11-29 · 基线：`master@83499f2`（工作区干净，39 个提交）
> 方法：入口与关键路径逐行阅读 + 全量模块分工梳理 + `cargo test` / `pnpm build` 实跑。
> 标注约定：**【已核实】**＝本文档撰写时亲自读过该处代码或跑过命令；**【待核实】**＝来自代码推断，需实测确认。

---

## 1. 一分钟速览

| 项 | 事实 |
|---|---|
| 是什么 | Tauri 2 桌面 AI 助手：常驻托盘 + 自绘窗口，接任意 OpenAI 兼容接口，自带 17 个本地工具（文件/命令/MCP/文档） |
| 技术栈 | Rust 后端（26 文件 7 891 行）+ 原生 ES Module 前端（28 文件 6 443 行，无框架无 TS），SQLite 本地库 |
| 规模 | 约 1.43 万行源码；前端最大单文件 `chat/composer.js`（618 行）、后端最大 `tools/mcp/files.rs`（1 183 行） |
| 质量基线 | `cargo test` 166 通过 / 0 失败（1.5 s）**【已核实】**；`pnpm build` 成功但主 chunk 604 KB 有体积告警 **【已核实】**；**无前端测试、无 lint 配置、无 CI** |
| 发布形态 | 本机只有 `target/debug` 产物，**从未在本机打过 release 包** **【已核实】** |
| 数据现状 | 活跃数据在 `%USERPROFILE%\NibChat\`（history.db 6.3 MB + WAL 1.5 MB）；仓库内 `.nibchat/` 是迁移前的旧数据（已被 gitignore） **【已核实】** |
| 一句话评价 | 架构分层清楚、注释质量高、单测密度罕见地好；**但"最后 5% 的接线"存在多处断点**，且有 3 个必现的用户可见缺陷 |

**三条最重要的结论**

1. **有 3 个"必现但没被发现"的断线**：设置页改工作目录必失败、MCP 行编辑第二次起静默丢失、取消生成后仍会执行已到达的工具。都不是架构问题，是接线问题。
2. **安全模型是"工作目录 + 审批弹窗"两道闸，但两道闸都有明确的绕过面**（不 canonicalize 的路径判定、按名字猜只读、审批全局单槽）。桌面单人使用可接受，一旦分享给他人就需要处理。
3. **豆包能力是"半成品在飞"**：登录态采集（脚本 + 命令 + UI）已完整落地，但**没有任何 provider 消费它去发对话**，配置文件里已出现 `"protocol": "doubao"` 这种当前代码不认识的字段。这是下一步最需要定方向的地方。

---

## 2. 运行形态与技术栈

```
┌─ 前端 (WebView2) ─────────────────────────────────┐
│ index.html → src/main.js                          │
│   app/shell.js 一次性 innerHTML 铺骨架            │
│   app/views.js 单槽位视图状态机（聊天 / 历史 / 设置）│
│   chat/ 消息时间线 · composer 输入 · conversation 编排│
│   render/ marked+KaTeX+hljs+DOMPurify             │
│   settings/ 5 个分区模块（约定式 id 绑定）          │
└───────────────┬───────────────────────────────────┘
                │ invoke(42 个命令) / listen(8 个事件)
┌───────────────┴───────────────────────────────────┐
│ Rust 后端                                          │
│   agent/   对话循环 · 投影 · provider(SSE) · 权限   │
│   tools/   17 个内置工具 + MCP stdio 客户端         │
│   app/     路径 · SQLite · 快捷键 · 托盘 · 剪贴板    │
└───────────────┬───────────────────────────────────┘
                │
   %USERPROFILE%\NibChat\  ← history.db / models.json / permissions.json
        ↑ 可用 NIBCHAT_CONFIG_DIR 覆盖
```

- **窗口**：540×666，`decorations:false` + `transparent:true` + `shadow:false`，标题栏全自绘（圆角/阴影 CSS 模拟）。关闭按钮被改写为"隐藏到托盘"，**没有真正的退出按钮**（只能托盘右键退出）。
- **无路由**：只有一个 `?demo` 查询参数用于演示模式。
- **无单实例**：两个进程共享同一个 `history.db`（WAL）与配置 JSON。
- **依赖特点**：`rusqlite(bundled)`、`reqwest(rustls)`、`pdfium-render` + `lopdf`（两套 PDF 引擎）、`calamine`、`rmcp`、`windows-sys`（剪贴板）。
- **release profile 有讲究**：故意不用 `panic = "abort"`，注释说明是为了让第三方解析库 panic 时只失败单个文件（`Cargo.toml:48-53`）。

---

## 3. 代码地图

### 3.1 后端 `src-tauri/src`（26 文件 / 7 891 行）

| 文件 | 行 | 职责 | 备注 |
|---|---|---|---|
| `main.rs` | 75 | Builder 链、42 命令注册、setup 四步 | 全项目唯一的装配点，读它就能看全 |
| `agent/chat.rs` | 624 | 一轮对话编排 + `send_chat`/`cancel_stream`/`queue_user_input` | `run_turn` 144 行是最热函数 |
| `agent/projection.rs` | 470 | SQLite `parts` → OpenAI `messages` | 系统提示词也在这里 |
| `agent/providers/mod.rs` | 566 | 唯一协议实现：OpenAI 兼容 `chat/completions` + 手写 SSE | 文件名"providers"复数有误导性 |
| `agent/models.rs` | 588 | 模型配置内存态 + `models.json` + 8 个命令 | 密钥打码返回 |
| `agent/permissions.rs` | 591 | 审批三态、白名单、oneshot 往返、120 s 超时 | 全局单槽 `pending` |
| `agent/document.rs` | 556 | Excel/PDF/Word/文本 → 文本（12 000 字符截断） | 系统 ANSI 代码页兜底 |
| `agent/pdf_text.rs` | 198 | PDFium 封装：取字 / 渲页 / 页数 | DLL 路径含编译期绝对路径 |
| `agent/pdf_images.rs` | 292 | lopdf 遍历对象树导出内嵌图 | 只支持 DCT/Flate |
| `agent/doubao.rs` | 287 | 豆包网页登录态采集（非 provider） | 见 §7.3 |
| `agent/text.rs` | 7 | 单行截断 | |
| `tools/mcp/mod.rs` | 585 | 工具注册表 + 命名空间 + MCP 子进程 + `which` | `call_tool` 无超时 |
| `tools/mcp/files.rs` | 1 183 | 12 个文件工具 + 路径安全基座 `resolve` | 约 700 行是测试 |
| `tools/mcp/builtin.rs` | 585 | `run_command`/`run_shell`/`list_tools`/增删 MCP | PowerShell `-EncodedCommand` |
| `tools/mcp/uploads.rs` | 511 | 附件落盘、去重、文件夹导入 | 单文件 32 MB（仅 `save`） |
| `tools/mcp/commands.rs` | 231 | 工作目录 / MCP / 附件的 11 个命令 | |
| `app/paths.rs` | 447 | 配置目录、工作目录、历史、危险路径黑名单、旧数据迁移 | 约 60% 是测试 |
| `app/storage.rs` | 205 | SQLite schema + 4 个命令 | **无迁移机制** |
| `app/shortcuts.rs` | 267 | 全局热键注册/更新/回滚 | 注册失败只 `eprintln!` |
| `app/clipboard.rs` | 319 | Win32 剪贴板读写 | 原始 RGBA base64 过 IPC |
| `app/screen_overlay.rs` | 921 | 常驻全屏 Win32 窗口：抓屏、框选、裁剪、存 PNG | `SetWindowDisplayAffinity` 把主窗口排除出截屏 |
| `app/tray.rs` / `window.rs` / `bootstrap.rs` | 46/45/17 | 托盘、窗口、启动装配 | 都很薄 |

### 3.2 前端 `src`（28 文件 / 6 443 行）

| 目录 | 文件（行） | 职责 |
|---|---|---|
| 入口 | `main.js`(171) | 接线板：把 12 个模块的句柄互相注入 |
| `app/` | `shell.js`(42) `views.js`(136) `window-controls.js`(30) `icons.js`(19) `demo.js`(68) | 骨架、视图状态机、标题栏、图标、演示数据 |
| `chat/` | `composer.js`(618) `chat.js`(525) `conversation.js`(331) `history.js`(213) `workspace-toggle.js`(190) `approval-dialog.js`(157) `scroll-memory.js`(112) `permission-toggle.js`(72) `clipboard-image.js`(26) `screen-capture.js`(56) | 输入、渲染时间线、回合编排、历史、工作目录、审批、滚动记忆、截图 |
| `render/` | `markdown.js`(123) `media.js`(267) | 三层净化管线、媒体卡片、灯箱 |
| `settings/` | `layout.js`(276) `model-settings.js`(398) `mcp-settings.js`(273) `workspace-settings.js`(183) `doubao-settings.js`(122) `settings.js`(76) | 静态 HTML + 5 个分区模块 |
| `ui/` | `context-menu.js`(148) `shortcut-recorder.js`(165) `clipboard.js`(14) | 右键菜单、快捷键录制、复制 |
| `styles/` | `styles.css`(1 512) `messages.css`(912) | 外壳+设置 / 消息+卡片 |

**依赖方向**（`src/README.md` 声明，实测一致）：`ui/` 与 `render/` 是叶子，`app/views.js` 只定契约，`chat/` 负责业务编排，`main.js` 只做装配。

---

## 4. 三条主数据链

### 4.1 一轮对话（最核心，务必先理解这条）

```
① 输入 Enter                composer.js:428  快照 text/files → 清空 UI → 本地先渲染用户气泡
② 组装 parts                composer.js:212  text / image(base64) / file(先 save_attachment 拿路径) / folder(import_folder)
③ 广播 nibchat:send        composer.js:300 → main.js:126
④ 判定插话还是新请求        main.js:133     runner.hasActiveStream() ? queue_user_input : runner.send
⑤ 先落库再请求              conversation.js:99  history.record → append_message（后端从 DB 读，不接受 messages 参数）
⑥ 挂 6 个监听               conversation.js:168  reasoning / tool-call / input-accepted / delta / done / error
⑦ invoke send_chat          conversation.js:213 后端 spawn 后立刻返回 stream_id
⑧ 后端取配置+读历史+投影    chat.rs:151-165  snapshot → storage.messages → build_messages(首条 system)
⑨ 工具清单                  chat.rs:208      McpManager.tools() → 名字统一成 "server__tool"
⑩ 轮次循环（≤200 轮 / ≤500 次调用）
     ├ drain_queued_input     插入用户中途发的话（并发 chat://input-accepted）
     ├ attach_queued_images   工具产生的图 → 一条 user 多模态消息
     ├ stream_once            POST /chat/completions，SSE → chat://delta / chat://reasoning
     ├ 无 tool_calls  → answer_late_input（≤3 轮补答）→ 结束
     ├ 有 tool_calls  → 逐条串行：审批 → 执行 → chat://tool-call(running/done) → 结果回灌(≤20 000 字符)
     └ 超限 → wrap_up（注入一条 user 提示，不带 tools 再流一次）
⑪ 结束                      chat.rs:186 emit chat://done → 前端 finish()
⑫ 前端落库                   conversation.js:146  stream.parts → persistSplit → append_message
```

关键设计取舍（都写在注释里，符合工程直觉）：

- **落库在前端**：后端只读历史、不写助手消息。好处是消息形状（`parts`）由渲染层定义；代价是**关窗/崩溃即丢整轮回复**，错误分支也不落库。
- **取消是软取消**：`cancel_stream` 只从 `ActiveStreams` 删 id，回调返回 `false` 让 SSE 循环提前退出，**不中断已发出的 HTTP 请求**。
- **工具串行执行**：审批弹窗天然串行、结果顺序稳定；代价是多工具轮次延迟线性叠加。

### 4.2 工具审批

```
模型要调工具 → permissions::decide
   ├ 内置只读白名单(10 个) 或 外部工具名匹配 read_*/list_*/get_*/search* → 直接允许
   ├ mode=always → 允许
   ├ mode=session → 查 session_allowed
   └ 否则 → 占住唯一的 pending 槽 → emit chat://approval-request → 等 120 s
            → 前端 respond_approval(id, allowed, remember)
            → 后端以自己记录的 tool/server 为准（不信任前端传参）→ oneshot 回传
```

`begin_turn` 会在每轮开始时把挂起的审批直接拒掉；新审批到来会**顶掉**旧的那个（旧请求收到"用户拒绝"）。

### 4.3 附件与文档

```
拖入文件 → composer 分类（图片走多模态；其他落 <workspace>/uploads/）
模型需要内容 → read_document（32 MB 上限）
   ├ xlsx/xls/ods → calamine，逐 sheet，单 sheet ≤2 000 行
   ├ pdf          → PDFium 文字层（中文 GBK-EUC-H 由引擎处理，非自研解码）
   ├ docx         → zip 解 document.xml + 手写 XML 扫描
   ├ ppt/pptx     → 明确拒绝并提示转 PDF
   └ 文本/代码     → UTF-8 优先，失败走系统 ANSI 代码页
输出统一截断 12 000 字符并附 note
```

---

## 5. 前后端契约

### 5.1 命令（42 个，全部在 `main.rs:29-72` 注册）

| 组 | 命令 |
|---|---|
| 窗口 | `minimize_window` `toggle_always_on_top` |
| 快捷键 | `get_shortcuts` `set_shortcuts_suspended` `update_shortcut` |
| 存储 | `create_conversation` `list_conversations` `append_message` `load_messages` |
| 模型 | `get_model_config` `save_model_config` `clear_model_api_key` `model_config_path` `test_model_config` `list_models` `list_saved_models` `set_reasoning_effort` `set_active_model` |
| 对话 | `send_chat` `cancel_stream` `queue_user_input` |
| MCP/工作目录/附件 | `get_mcp_servers` `save_mcp_servers` `refresh_mcp` `get_workspace` `set_workspace` `get_workspace_history` `forget_workspace` `save_attachment` `save_folder` `import_folder` `open_workspace_file` |
| 权限 | `respond_approval` `get_permission_state` `set_approval_mode` |
| 剪贴板 | `clipboard_has_image` `read_clipboard_image` `copy_image_to_clipboard` |
| 截图 | `begin_screen_capture` `discard_screenshot` `get_capture_config` `set_capture_config` |
| 豆包 | `doubao_login` `doubao_login_state` `doubao_account` |

无用命令：`save_folder`（浏览器端文件夹上传）在前端已无调用者，是 `import_folder` 取代后的残留。

### 5.2 事件（8 个）

`chat://delta` `chat://reasoning` `chat://tool-call` `chat://input-accepted` `chat://done` `chat://error` `chat://approval-request` `shortcut:new-chat` / `shortcut:history`。

所有 `chat://*` 都带 `streamId`，前端按 streamId 过滤——**但过滤发生在 streamId 赋值之前**（见 P1-3）。

### 5.3 数据形状

- **持久层 snake_case**（`StoredMessage` 没有 `rename_all`）：`{id, conversation_id, role, parts[], created_at}`。
- **`parts` 是渲染层的时间线**：`text` / `markdown` / `reasoning` / `image` / `file` / `folder` / `tool`。
  - 后端只消费前 6 种，`reasoning` 和 `tool` **显式丢弃** → 多轮之后模型完全不知道自己调用过什么工具。
  - 附件不在请求里回填全文，只给"已保存到 <路径>，需要时用 read_document"。
- **请求层 snake_case（OpenAI 线格式）**：`ChatMessage{role, content|parts, tool_calls, tool_call_id}`；`Content` 是 untagged string|array；多模态 `{type:"image_url", image_url:{url:"data:..."}}`。

### 5.4 内置工具（17 个，名字对模型暴露为 `shell__<tool>`）

`read_file` `write_file` `edit_file` `delete_files` `list_dir` `search` `workspace_info` `read_binary_info` `read_document` `extract_pdf_images` `render_pdf_pages` `read_media_file` ＋ `run_command` `run_shell` `list_tools` `add_mcp_server` `remove_mcp_server` **【已核实】**。

> README 的工具表只列了 9 个，缺 `delete_files`、`workspace_info`、`extract_pdf_images`、`render_pdf_pages`、`read_media_file`、`list_tools`。文档落后于实现。

---

## 6. 数据与配置

### 6.1 落盘位置（`paths.rs:23-33`）

优先级：`NIBCHAT_CONFIG_DIR` → `%USERPROFILE%\NibChat` → Tauri `app_config_dir`。

| 文件 | 内容 | 敏感度 |
|---|---|---|
| `history.db`(+-wal/-shm) | 会话与消息，WAL 模式，`busy_timeout=3s` | 中（对话内容） |
| `models.json` | provider/baseUrl/model/**apiKey 明文**/reasoningEffort | **高** |
| `permissions.json` | `{mode, alwaysAllowed[]}` | 中 |
| `shortcuts.json` | 三个 accelerator | 低 |
| `mcp.json` | 外部 MCP 服务定义（含 env，可能含 token） | **高** |
| `workspace.txt` / `workspaces.json` | 当前/历史工作目录（≤10 条） | 低 |
| `doubao_identity.json` | cookie（含 `sessionid`）/ localStorage / UA / 设备指纹 | **最高** |
| `workspace/` `workspace/uploads/` | 模型可读写区；附件 | 中 |

### 6.2 DB schema（`storage.rs:52-67`）

```sql
conversations(id TEXT PK, title TEXT NOT NULL, created_at INTEGER, updated_at INTEGER)
messages(id TEXT PK, conversation_id TEXT REFERENCES conversations ON DELETE CASCADE,
         role TEXT, parts TEXT /*JSON*/, created_at INTEGER)
INDEX messages_conversation_index(conversation_id, created_at)
```

**没有 `PRAGMA user_version`，没有迁移脚本**——只有 `CREATE TABLE IF NOT EXISTS`。同时**没有改名/删除会话的能力**（后端只有 4 个命令），也没有分页/搜索。现场库已 6.3 MB，会话上千条后启动与列表刷新会明显变慢。

### 6.3 现场数据（本机实测）**【已核实】**

- 活跃库：`%USERPROFILE%\NibChat\history.db` 6 344 704 B，WAL 1 545 032 B（说明 WAL 从未 checkpoint 到 0）。
- `models.json` 里多出一个当前代码**不认识的字段** `"protocol": "doubao"`（`ModelConfig` 结构体没有这个字段，serde 默认忽略，下次保存即消失）——这是"豆包协议"方向的遗留标记。
- `permissions.json`：`mode: "ask"`，`alwaysAllowed: ["shell__delete_files"]`（用户曾勾过"删除不再询问"）。
- 仓库内 `.nibchat/` 是旧数据（含一份 6 MB 历史库、两个 PDF、以及一份**带明文的旧 apiKey**）。已被 gitignore，可安全删除。

---

## 7. 安全模型与实现现状

### 7.1 三道闸

1. **工作目录边界**（`files.rs:316-351`）：绝对路径直接拒、`..` 词法令量折叠后必须仍是 root 的祖先链、拒绝盘符前缀。**不做 `canonicalize`**——因此 symlink / NTFS junction 可以带路到目录外。
2. **审批弹窗**（`permissions.rs`）：内置只读工具白名单放行，其余按 mode 判定。删除是唯一有"不再询问"选项的高危操作。
3. **渲染净化**（`markdown.js`）：`marked` 的 `html` renderer 先把原始 HTML 转义成文本 → DOMPurify(`html`+`mathml` profile) → 链接/图片再过一层 URL 白名单 → 外链交系统浏览器。全项目只有 3 处 `innerHTML`，其中 2 处是静态模板，唯一动态的一处经过上面三层。

### 7.2 已知缺口

| 缺口 | 位置 | 现实风险 |
|---|---|---|
| 路径判定不解析 reparse point | `files.rs:316-351` | 工作目录内的 junction 可读写目录外；需要用户先放一个链接进来 |
| 只读判定按**名字前缀** | `permissions.rs:158-169` | 外部 MCP 把破坏性工具命名为 `read_xxx` 即永久免审批 |
| `forget_workspace(deleteFiles=true)` 跳过"必须在历史里"的检查 | `commands.rs:115` → `paths.rs:111-116` | WebView 内任意 JS 可递归删除**任意非黑名单目录**（`D:\Projects`、`%USERPROFILE%\projects` 都放行） |
| 审批全局单槽 | `permissions.rs:48` | 两会话并发审批互相踢掉；`begin_turn` 会掐掉别的流 |
| `run_command` 的 `cwd` 不限制在 workspace | `builtin.rs:108-113` | 配合 always 模式 = 无人值守任意执行 |
| 系统提示词里写了权限语义 | `projection.rs:12-17` | "用户点允许就是你获得了授权""不要以安全限制为由拒绝删除"——把产品策略塞进提示词，与名字启发式叠加后弱化边界 |
| 凭据明文落盘 | `models.json`、`doubao_identity.json`、`mcp.json` | 无 DPAPI/keychain；本机同用户进程可读 |
| CSP 偏宽 | `tauri.conf.json:28` | `connect-src https:` + `img-src http:` 允许任意外发/远程图加载（追踪像素） |

好消息：`respond_approval` 不采信前端传的 tool/server（`permissions.rs:329-341`），审批回传不能被伪造工具名；DOMPurify 的三层管线在真机上很难打穿（`<style>` 被放行是唯一需要收的点）。

### 7.3 豆包：一个"半成品在飞"的功能

已有：`scripts/doubao-login.mjs`（435 行，CDP 驱动 Chrome/Edge，RC4 + 自定义 base64 解设备指纹）、3 个命令、设置页一张卡片、二进制里内嵌的脚本资源。

缺口：**没有任何 provider 消费 `doubao_identity.json` 去发对话**。`providers/mod.rs` 里只有 OpenAI 兼容一种协议；`"protocol": "doubao"` 字段结构体不认识。所以现在点"登录豆包"能拿到登录态与昵称，但**不能用来聊天**。

其他不一致：脚本头注释要求 Node 22+，Rust 侧报错文案说 Node 18+；`kill_on_drop(false)` + 15 分钟阻塞且无取消入口。

---

## 8. 问题清单

### P0 — 必现、用户可见、修起来很小

| # | 位置 | 问题 | 影响 | 状态 |
|---|---|---|---|---|
| P0-1 | `settings/workspace-settings.js:34,44` | `save.disabled` 引用了**未声明的变量**（该分区根本没有保存按钮，是复制粘贴残留）。`commit()` 第一行即抛 `ReferenceError`，`set_workspace` 永远不会被调用 | 设置页选目录/回车/失焦全部失效，错误行显示 `save is not defined`，极易误判为后端 bug。**输入栏的工作目录切换是另一条路径，所以只有设置页坏** | **【已核实】** |
| P0-2 | `settings/mcp-settings.js:134-148` | `onChange` 闭包捕获旧的 `server` 对象，用 `servers.indexOf(server)` 找位置；首次编辑后数组元素已被替换成新对象 → 之后 `indexOf` 恒为 -1，改动**静默丢弃**；同一原因"移除"按钮点了没反应 | 一行 MCP 配置只有第一个改的字段能存进去；保存得到半更新配置 | **【已核实】** |
| P0-3 | `agent/chat.rs:234,239,282` | 取消只在**轮首**检查（`is_active`）。用户点停止时 `stream_once` 的回调返回 false 提前退出，但**已收到的 `tool_calls` 仍被返回并继续执行**（含审批弹窗与写操作） | "取消"不可靠：点了停止仍可能写文件/跑命令 | **【已核实】** |
| P0-4 | `chat/conversation.js:168-213` | 6 个 `listen()` 写在 `try` **之外**（try 只包 `invoke`），且 handler 用 `streamId !== event.streamId` 过滤，而 `streamId` 要到 213 行才赋值 | ① 任一 listen 失败 → `run()` 抛未捕获异常，该会话**永久 busy**（停止无效、后续消息进黑洞）；② 首包 delta 有概率被 `null` 比较丢掉 | **【已核实】**（①的因果链完整；②需实测频率） |

### P1 — 明确缺陷，影响体验或数据正确性

| # | 位置 | 问题 | 状态 |
|---|---|---|---|
| P1-1 | `chat/composer.js:280-296` | 先清空输入与附件，再 `await buildParts()`；失败直接 `return` → **用户文字和附件静默消失**，无草稿恢复 | 【待核实】按代码路径必现 |
| P1-2 | `chat/conversation.js:241` + `chat.js:260-270` + `history.js:162` | 插话气泡不在 `roots[]` 里：切走会话再切回/重开，**插话消息消失**（要等整轮结束才从 DB 回来） | 【待核实】 |
| P1-3 | `render/markdown.js:113-115` | DOMPurify 用 `html` profile，放行 `<style>` 与 `style` 属性，而 CSP 是 `style-src 'unsafe-inline'` → 全屏伪造 UI 的可能面。当前靠 `renderer.html` 转义这一道单点防御 | 【待核实】 |
| P1-4 | `ui/context-menu.js:142` + `main.js:108` | 两处 `keydown` 都在 `document` 捕获阶段；菜单里 `stopPropagation()` **挡不住同节点其它监听器**（要 `stopImmediatePropagation`）→ 设置页开着菜单按 Esc 会同时关掉菜单和面板 | 【待核实】 |
| P1-5 | `agent/providers/mod.rs:318` | `reqwest::Client` **没有任何 timeout**；`mcp/mod.rs:363` 的 `call_tool` 也没超时；`cancel_stream` 不中断在途请求 | **【已核实】** |
| P1-6 | `agent/providers/mod.rs:339-398` | 手写 SSE：只认 `data:` 行、只按 `\n` 切、末行无换行丢弃。若网关忽略 `stream:true` 直接返回整段 JSON → **一行 `data:` 都没有 → 空回复且不报错** | 【待核实】 |
| P1-7 | `agent/providers/mod.rs` 全文 | **无重试、无退避、无 429/5xx 分类、无 token 统计** | **【已核实】** |
| P1-8 | `tools/mcp/builtin.rs:119-136` | 子进程输出逐行累加到 String，**只在结束后**才截断到 20 000 字符 → 洪水输出会在 30 s 内吃掉数百 MB | 【待核实】按代码路径成立 |
| P1-9 | `tools/mcp/mod.rs:355-370` | `call_tool` 在 `.await` 期间**持着全局 `clients` 互斥锁** → 一个卡住的 MCP 会阻塞整个工具层（含状态查询与重连） | 【待核实】 |
| P1-10 | `app/storage.rs:148-160` | `insert_message` 两条写（插消息 + bump `updated_at`）**不在事务里**；且 async 命令里直接同步跑 rusqlite | 【待核实】 |
| P1-11 | `app/shortcuts.rs:136-141` | 启动时全局热键注册失败只 `eprintln!`，而 release 是 `windows_subsystem="windows"` → **日志不可见**，用户长期以为快捷键生效 | **【已核实】** |
| P1-12 | `settings/layout.js:258-272` | 「系统 / 托盘：已启用」是纯静态文案，无配置项无命令——**假开关** | 【待核实】 |

### P2 — 健壮性、可维护性、文档漂移

| # | 内容 |
|---|---|
| P2-1 | **README 已漂移**：仍写数据在 `.nibchat/`（实际已迁到 `%USERPROFILE%\NibChat`）；工具表只列 9/17 个；**完全没提豆包登录**（今天刚上的功能） |
| P2-2 | 样式零令牌：全项目只有 1 处 `var(--…)`；暗色模式靠 `@media (prefers-color-scheme: dark)` 里 142 行"逐选择器重写"；字号 9–19 px 混用、圆角 15 种值 |
| P2-3 | 无 lint / 无前端测试 / 无 CI；`cargo test` 166 个但**没有任何前端测试**覆盖那两个 P0 |
| P2-4 | 复杂度热点：`chat.js` 的 `createAssistantStream`（283 行闭包管 6 种状态）、`chat.rs::run_turn`（144 行 5 个关注点）、`files.rs`（1 183 行）、`layout.js`（HTML + 60 行业务教程 + 两份重复常量） |
| P2-5 | UI 一致性：图标同时存在 SVG 组件、字符 `×`、emoji `📁`、CSS 伪元素 `✓` |
| P2-6 | 无单实例；`history.db` 双开共享；`uploads/prune(50)` 按 mtime 全局淘汰可能删掉旧会话仍在引用的附件 |
| P2-7 | `image` crate 只编译 `png` feature，但 `read_media_file` 白名单放行 jpg/gif/webp → 这些格式必然解码失败 |
| P2-8 | 无 i18n：文案硬编码中文，`Intl.DateTimeFormat` 固定 `zh-CN`，后端错误串也是中文 |
| P2-9 | 可访问性：输入框 `outline:none` 只改边框色；右键菜单无键盘导航、`aria-checked` 配错 role；`PanelView.initialFocus` 是死参数 |

### 值得记录的"做得好"

- 注释密度与质量都高，且解释的是**取舍**而不是复述代码（如"不用 9222 因为会撞 Tauri 调试端口""不用 panic=abort 因为第三方解析库会 panic""Esc 直接收窗口太容易误触"）。
- UTF-8 跨 chunk 边界的 SSE 修复、`_ROUTER_DATA` 用 serde 流式解析避免"字符串里含花括号"、`resolve` 的词法折叠，都是踩过坑之后写对的。
- 后端单测覆盖的是**行为契约**（如"reasoning 不进投影""附件不回填全文""删除拒绝 `..`""文件夹树有序"），不是覆盖率凑数。
- 审批回传以后端记录为准、URL 三层白名单、`renderer.html` 先转义——安全上有正确的直觉。

---

## 9. 改进路线（按投入产出比排序）

### 第一步：修 4 个 P0（半天，每处 3–20 行）

1. `workspace-settings.js` 删掉两行 `save.disabled`；把 `void commit()` 换成 `.catch(e => setHint(String(e), true))`。**一行级修复换回一整个功能。**
2. `mcp-settings.js` 的行状态改成稳定 draft 对象（`const draft = {...server}`，`emit` 时 `Object.assign`），或按索引 `servers[i] = next`。顺手把 `args.split(/\s+/)` 换成引号感知解析（Windows 路径含空格是高频场景）。
3. `chat.rs` 取消：`ActiveStreams` 里存 `CancellationToken`，在**每个工具执行前**和每个 SSE chunk 后检查；`stream_chat` 用 `select!` 包住，请求 drop 即断连。
4. `conversation.js`：把 6 个 `listen` 放进 try；`streamId` 赋值前**接受**事件（缓冲后 flush），赋值后再开始过滤。

### 第二步：安全与稳态（2–3 天）

5. 路径安全收敛成一个函数：`canonicalize` + 校验 reparse point + 规范化后前缀比较 + 拒绝 ADS/保留名；`remove_workspace` 复用同一套。
6. `forget_workspace(delete_files=true)` 必须"目标在当前 workspace 内"或"明确在历史里"；路径比较规范化且大小写不敏感；`delete_files` 加进 `ALWAYS_CONFIRM_TOOLS`。
7. 只读判定只对内置 `shell` 生效；外部 MCP 改用协议自带的 `annotations.readOnlyHint`，缺失即视为需确认。
8. 审批 `pending` 从单槽改成 `HashMap<stream_id, Pending>`；`begin_turn`/`cancel_stream` 只清本流。
9. HTTP 与 MCP 都加超时；`call_tool` 不在 `.await` 期间持锁；退出时显式 `cancel()` 所有 MCP client。
10. 从 `SYSTEM_PROMPT` 删掉权限语义那几句。

### 第三步：结构收敛（按需，不必一次做完）

11. **provider 改成事件流**：`Finish{reason}` / `Usage` / 解析失败计数 / 非 SSE 回退 / 429+5xx 指数退避。这同时解掉"空回复不报错"和"零 token 统计"。
12. **落库挪回后端**：`run_turn` 的两个出口直接写 assistant 消息，消灭"关窗丢回复"与"错误分支不落库"。
13. **流式渲染改追加式**：只重渲染"最后一个未闭合块"，已封口段落转静态节点。当前是每帧对全文重跑 `marked + DOMPurify + innerHTML`，长答案 + 公式是 O(n²)。
14. `storage.rs`：`user_version` 迁移 + 事务 + `delete/rename_conversation` + 分页；顺手把同步 rusqlite 与 `std::fs` 移出 tokio worker。
15. 样式令牌化 + 把设置面板 CSS 拆出去（约 900 行），暗色块 142 行可压到 ~20 行。
16. 豆包：先定方向——要么补一个消费身份的 provider，要么明确它是"只做登录态采集"的实验功能并写进 README。

---

## 10. 未确认项（需要实测，不在本文断言范围内）

1. 首包 delta 被丢的实际频率（取决于 Tauri IPC 投递与 `spawn` 的先后）。
2. 插话消息在切会话后消失的复现难度（代码路径成立，未跑）。
3. `stopPropagation` 导致的 Esc 双触发（JS 语义上成立，未在真机点验）。
4. DeepSeek 是否接受 `reasoning_effort`（若不接受，选 low/medium/high 会稳定 400）。
5. rmcp 的 `RunningService` drop 时是否真的杀掉 MCP 子进程。
6. PDFium 全局单例在并发工具调用下的线程安全性。
7. `image` crate 缺 feature 导致的 jpg/webp 解码失败是否被上游兜住。
8. 豆包对话能力是否存在于本仓库之外的实现。
