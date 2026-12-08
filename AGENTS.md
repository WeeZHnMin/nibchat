# NibChat — 开发约定

给所有在本仓库写代码的 agent 看的。开工前先读完，这些是从真实踩坑里总结出来的硬约束。

## 这是什么

Tauri 2 桌面 AI 助手。**Rust 后端 + 原生 ES Module 前端**，无框架、无 TypeScript、无前端构建插件。

- 后端：`src-tauri/src/`（Rust 2021）
- 前端：`src/`（原生 JS，Vite 只做打包）
- 数据：SQLite，落在 `%USERPROFILE%\NibChat\`（可用 `NIBCHAT_CONFIG_DIR` 覆盖）

## 先读这些

| 文件 | 内容 |
| --- | --- |
| [README.md](README.md) | 功能、工具清单、数据位置、安全模型 |
| [src/README.md](src/README.md) | 前端目录结构与依赖方向 |
| [docs/PROJECT-OVERVIEW.md](docs/PROJECT-OVERVIEW.md) | 全景梳理（注意：部分结论已过时） |
| `docs/doubao-*.md` | 豆包协议逆向记录，改豆包相关代码前必读 |

## 构建与运行

```powershell
pnpm install
pnpm tauri dev      # 开发（窗口 + vite 热更）
pnpm tauri build    # 打包安装包
```

- 前端单独构建：`pnpm build`（输出 `dist/`，被 Tauri 嵌入）
- 后端单独检查：`cd src-tauri && cargo check`
- 测试：`cd src-tauri && cargo test --bin nibchat`（**没有 library target**，不能 `cargo test --lib`）
- 带 `#[ignore]` 的是真机测试（要联网 / 要真实豆包账号 / 要真实上传），别在 CI 里跑

### 编译 BoringSSL 依赖（必须）

`ratatoskr-web`（联网搜索）底层 `wreq` 用 **BoringSSL**，编译需要：

- **CMake**（≥3.20）
- **NASM**（x86_64 汇编）
- **libclang**，并设 `LIBCLANG_PATH`

Windows 本机当前：NASM 在 `%LOCALAPPDATA%\bin\NASM`，LLVM 在 `C:\Program Files\LLVM\bin`。
若在新机器上 `cargo check` 报 `boring-sys` 失败，先确认这三样，再重试。

## 代码风格（强制）

1. **注释只写「为什么」，不写「是什么」。** 复述代码的注释不要写；解释取舍、坑、反直觉行为的注释要写。
2. **不要留调试代码。** 提交前清掉 `eprintln!`（除真正的失败提示）、`console.log`、临时命令。
3. **不要在提交信息里加 AI 署名**（`Co-Authored-By` 之类）。正文结束就停。
4. 中文文案、中文注释、中文错误信息，与现有代码保持一致。
5. 不引入框架、不引入 TypeScript、不引入状态管理库。前端就是原生 JS。

## 架构硬约束

**分层单向**：`feature` → `agent` → `app`（基础设施）→ `tools`。反向依赖一律不行。

- `app/paths.rs` 是**所有路径和系统查找的唯一入口**（配置目录、工作目录、`which`）。不要在别处手拼路径。
- `ui/format.js` 是所有格式化函数的唯一入口。
- 前端 `ui/` 与 `render/` 是叶子模块，`app/views.js` 只定义契约，`chat/` 负责业务编排，`main.js` 只做装配。

### 后端约定

- **工具层**：内置工具都挂在 `shell` 服务下，名字对模型暴露为 `shell__<tool>`。新增工具要同时改：`files.rs`/`builtin.rs` 的 JSON 定义、`tool_names()`、`builtin_tools()`、`call_builtin_with()` 的分派，以及豆包的 `doubao/tools.rs` 里的 `EXPOSED` 清单（两边要一致）。
- **同步阻塞的工具**（读盘、解析 PDF/Excel）必须走 `tokio::task::spawn_blocking`，不能直接在 async 上下文里跑。
- **子进程一律加 `CREATE_NO_WINDOW`**（`0x0800_0000`）。release 版是 `windows_subsystem = "windows"`，不设就会闪黑窗。
- **审批**：只有「全部允许」模式跳过审批；其余模式下**所有**工具（含只读）都要问。别给读取类工具开免审批口子。
- **落库在前端**：后端只读历史，助手消息由前端 `append_message` 写。改消息形状时两端一起改。

### 前端约定

- 没有路由，只有一个 `ViewManager` 单槽位状态机（聊天 / 历史 / 设置 / 翻译 / 翻译历史）。
- 事件监听统一在 `main.js` 的 `if (window.__TAURI_INTERNALS__)` 块里，`chat://*` 事件都带 `streamId`，要按它过滤。
- 样式没有设计变量（`--xxx` 极少），颜色写死。新增样式请贴近现有选择器风格，别引入 CSS 框架。

## 平台与安全

- **窗口**：540×666，`decorations:false` + `transparent:true`，标题栏全自绘。关闭按钮 = 隐藏到托盘。
- **单实例**：`tauri-plugin-single-instance` 必须**最先注册**，重复启动要唤出已有窗口。
- **CDP 调试端口 9334 只在 dev 构建开**，release 不能带。
- **路径边界已放开**：文件工具允许绝对路径和 `..` 上溯，安全靠审批而非路径限制。不要"顺手"加回路径限制，那会破坏模型读写整盘的能力。
- 模型返回的 HTML 必须过 `renderMarkdown`（marked → DOMPurify → URL 白名单），不要绕过。
- 密钥、豆包登录态只在本机配置目录，不写日志、不进聊天记录。

## 发布

- 工作流：`.github/workflows/release.yml`，手动触发，传版本号。
- 发布前 `scripts/bump-version.mjs` 会同步三处版本号（`package.json` / `Cargo.toml` / `tauri.conf.json`）。
- CI 里 Windows 用 choco 装 nasm/llvm，macOS 装 cmake 并设 `LIBCLANG_PATH`——**改构建依赖时两边都要照顾**。
- 安装器：NSIS，`perMachine`，`installerHooks` 在安装前清理旧版本残留。

## 提交前自检

```powershell
cd src-tauri && cargo check && cargo test --bin nibchat
cd .. && pnpm build
```

三条都过，再提交。别提交 `dist/`、`src-tauri/target/`、`src-tauri/gen/`（已在 `.gitignore`）。
