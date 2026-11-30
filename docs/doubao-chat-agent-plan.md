# 豆包纯对话 + 本地 Agent：构建方案（v2）

> 范围：**只做对话形态**（`agent_mode=2`）。云电脑 / 看图 / 附件上传全部不做（见 §8）。
>
> ⚠️ **本文的部分结论已被推翻**：附件上传链路后来逆出来了并已实现，见
> [doubao-attachment-protocol.md](doubao-attachment-protocol.md)。下方凡写「协议没有上传通道」
> 的段落都只反映当时的认知，不要再据此做取舍。
> 硬约束：**旧 OpenAI 协议路径的行为必须可证明地不变**（§1）。
> 协议事实来源：[项目全景](PROJECT-OVERVIEW.md)、[豆包协议设计](doubao-web-agent-design.md)。
> 许可证：NibChat 已切换为 PolyForm-Noncommercial-1.0.0（§7）。

---

## 进度（滚动更新）

| 阶段 | 状态 | 交付物 |
|---|---|---|
| **P0 地基** | ✅ 完成 | `models.protocol` + `doubao` 段 + **回退规则**（配置写着 doubao 但没有豆包段 → 走 openai）；`provider_sessions` 表 + `PRAGMA user_version` 迁移；`Storage::open_at` 可测化。新增 11 个测试（含「旧库迁移后仍可读」「残留 doubao 字段回退」） |
| **P1 协议客户端** | ✅ 完成 | `agent/doubao/{util,sign,mssdk,identity,body,sse,client}.rs`：SM3/换表 base64/RC4 变体、a_bogus 签名、msToken 刷新、登录态读取、请求体构造、SSE 分帧、一轮收发；`doubao_probe` 诊断命令 |
| **P1 真机验证** | ✅ 通过 | `cargo test -- --ignored doubao_live_probe`：两轮对话，「记住 42」→「42」，8 秒完成；签名、cookie、流式解析、多轮游标全部验证 |
| P2 接入聊天链路 | ✅ 完成 | `agent/doubao/turn.rs`：`doubao_send_chat`（复用 `chat://delta`/`done`/`error` 与 `ActiveStreams`，渲染/落库/停止按钮零改动）、`doubao_reset_remote`、`doubao_status`；`Chat::send_streaming` 边收边推、可被停止；游标每轮落库（重启可续聊）。前端：`chat/protocol.js` + `conversation.js` 三行分支 + 设置页协议开关与档位下拉 |
| **P2 验证** | ✅ 通过 | 浏览器实点：切到豆包 → 配置块出现、说明文案正确、档位两档、输入栏按钮变「豆包 · 快速」。后端 211 测试 + clippy 0 告警；真机流式探针收到 2 段增量且上下文正确 |
| **P2 修正：协议按会话** | ✅ 完成 | 之前做成了全局开关（选豆包就不能用 OpenAI，反之亦然），这是设计错误。现在 `conversations` 表有 `protocol` / `doubao_mode` 两列（迁移 v2），输入栏菜单里「豆包 · 快速 / 专家」与 OpenAI 模型列表并列，选谁只影响当前会话；发送时按会话自己的协议分派；设置页不再有协议开关，只保留登录状态提示 |
| P3 会话与模式 | 部分完成 | 档位切换、重启续聊、补课都已做；剩用量显示 |
| **P4 只读工具 agent** | ✅ 完成 | `doubao/{filter,tools}.rs` + `turn.rs` 改成循环：清单注入 → 流式过滤工具块 → 解析 → 审批 → 执行 → 结果当新消息回灌 → 再判断。只读四件套免审批；8 轮上限、1.5s 间隔、格式错给一次改正机会 |
| **P4 真机验证** | ✅ 通过 | 真机测试 `doubao_live_tool_protocol`：模型按要求只输出一个 `nibchat-tool` 块（还自己加了 `limit:1`）→ 解析出 `read_file` → 回灌假结果 → 模型直接收尾「README.md 的第一行内容是 `# NibChat`」且不再要工具 |
| **P5 写操作 agent** | ✅ 完成 | `tools::EXPOSED` 扩到 13 个：只读 8（read_file / list_dir / search / workspace_info / read_binary_info / read_document / extract_pdf_images / list_tools）+ 需确认 5（write_file / edit_file / delete_files / run_command / run_shell）。审批沿用现有弹窗，拒绝后不再重试；清单里写明哪些会弹窗。新增「累计回灌 60k 字符」上限。刻意不暴露 `read_media_file` / `render_pdf_pages`（图片通道豆包没有）与增删 MCP 服务 |
| **思考内容（专家模式）** | ✅ 完成 | 服务端确实下发，判据不是 `block_type`（见下）。识别后走 `chat://reasoning`，前端复用已有折叠块；正文不再混入思考 |
| **退出登录** | ✅ 完成 | 设置页豆包卡片加「退出登录」，二次确认后删登录态文件 + 清豆包远端游标（换账号后旧游标会指向别人的会话） |
| **停止语义修正** | ✅ 完成 | 之前「点停止」只打断读流，已经收到的工具块仍会被执行（写文件/跑命令），且审批等待不可取消（最长 120 秒）。现在：读流结束与每个工具开跑前各查一次 `is_active`；审批等待每 200ms 轮询停止状态，被停立刻退出。执行逻辑抽成 `run_blocks`（纯函数式、可注入 `active`），新增 9 个单测；顺手补上与 OpenAI 链路一致的 `begin_turn()` |
| **停止后的上下文一致性** | ✅ 完成 | 三处修正：① 停止时后端补一句「已停止」说明，前端不再抢先解绑监听（否则这句会丢），停止后的正文与说明都随正常 done 一起落库；② `doubao_catch_up_preview` 的 `fresh` 改为「远端会话是否建立过」，不再因为游标等于当轮用户消息就误报「全新会话」；③ `unread_messages` 与预览改用同一套规则，预览数字与实际补发内容一致。真机验证：停止时零正文 / 部分正文 / 工具参数已到三种情况都不重复发送，且已生成内容全部保留 |

### 思考内容是怎么区分的（真机抓包结论）

| 内容 | block_type | parent_id |
|---|---|---|
| 思考块（只有标题） | `10040` | 空 |
| 思考正文 | `10000` | **指向那个 10040 块** |
| 真正的回答 | `10000` | 空 |

另外还有不带类型的裸增量 `CHUNK_DELTA {"text":"..."}`，只能靠「当前正在收哪一块」归属。

所以判据是**「父块是不是思考块」**；只看 `block_type` 会把思考当正文——这就是最初那个 bug。

**P4 的边界**（刻意的）：
- 只放**只读**工具（`read_file` / `list_dir` / `search` / `read_document`）：全都命中权限白名单，不弹审批，先把闭环跑通；写文件与执行命令留给 P5
- 一条用户消息最多 8 轮工具调用，轮间 1.5 秒
- 工具结果单条截断 8k 字符，回灌格式带「还需要工具就继续，否则回答」的提示

**P2 的已知限制**（都是刻意的，不是 bug）：- 豆包模式**不支持「边说边插」**：生成中再发消息会排到这一轮结束后发出，不会丢
- ~~附件传不过去（协议没有上传通道）~~ → **已推翻**：上传链路已逆出并实现，见
  [doubao-attachment-protocol.md](doubao-attachment-protocol.md)
- 输入栏目前只显示档位、不能直接切换 —— P3 做
- 切换协议不会搬运历史对话：豆包只收到最后一条用户消息

**P0/P1 期间发现的协议事实**（已写进代码，不需要再查）：
- 事件集比文档多两个：`SSE_HEARTBEAT`（心跳）、`FULL_MSG_NOTIFY`（整条消息，可用作正文兜底）
- `SSE_REPLY_END` 会连发多次：`end_type` 1=正文结束、2=推荐问、3=整流关闭 → 只有 1 代表答复完整
- `STREAM_CHUNK` 除了文本 patch，还会带 `patch_object=50` 的元数据（`finish_reason_chat`、`sp_v2` 推荐问），一律忽略即可

---

## 会话与上下文：id 是怎么对应的

两个 id，各管各的，靠 `provider_sessions` 一张表连起来：

| | NibChat 本地 | 豆包服务端 |
|---|---|---|
| id | `conversations.id`（uuid4，本地生成） | `provider_sessions.remote_id`（服务端在 `SSE_ACK` 里下发） |
| 存在哪 | `history.db` 的 `conversations` 表 | 同一个库的 `provider_sessions` 表 |
| 谁维护 | 我们 | 豆包（我们只记三个游标） |
| 里面有什么 | 全部消息（`messages` 表，用来显示/导出） | 这段对话的上下文（模型真正看到的东西） |

游标三件套：`remote_id` + `section_id` + `last_index`（消息序号）。**每轮结束（含每轮工具执行完）都会更新**。

两条链路的发送方式完全不同：

- **豆包**：只发这一条新消息 + `client_meta` 里的三个游标 → 历史全在服务端，`messages` 表只发一条
- **OpenAI**：每轮从 `messages` 表**全量重建**再发（`projection::build_messages`），无状态

从历史记录加载时：只读本地 `messages` 渲染气泡，**不碰** `provider_sessions`。
真正的远端游标是等下次发消息时按 `conversation_id` 从库里读出来的，所以重启应用、切走再切回都不会丢。

三个边界（如实记录）：

1. 中途从 OpenAI 切到豆包 → 没有游标 → 新建远端会话 → 豆包**只看到最后一条**；
   反过来切回 OpenAI → 本地有全部消息 → 上下文**完整恢复**
2. 服务端把远端会话清掉了（太久没用）→ 我们不会自动发现，表现为发送报错；
   目前没有自动恢复（不知道豆包失效时返回什么信号，乱重试会把上下文清空）
3. 消息在服务端成功、但本地没写进助手回复（比如中途崩了）→ 本地少一条、服务端有。
   这是「上下文在云端、记录在本地」的固有代价

### 补课：切走再切回来怎么办

豆包会话聊到一半切去 OpenAI 聊了几轮，再切回豆包时，那几轮豆包是没见过的。
`provider_sessions.synced_message_id` 记着「远端最后看到的那条消息」，于是能算出缺口：

```
U1(豆包) → A1      远端看过 U1（synced = U1）
  ↓ 切到 OpenAI
U2 → A2            本地有，远端没有
U3 → A3
  ↓ 切回豆包，发 U4
    未读 = U1 之后的消息 = [A1, U2, A2, U3, A3]
    去掉紧跟的 A1（那是它自己说的）→ [U2, A2, U3, A3]
    U4 单独发，所以补课包里不含它
  → 一次请求发出：补课包 + U4
```

- 补课包最多 200 条 / 60000 字，单条截断 4000 字，从最近的往前取，被丢掉会注明
- 稳态（一直在豆包聊）补课包恒为空，不会重复发送

---

## 0. 我的思路（三句话）

1. **不动旧代码，只加新代码。** 用一个**新命令** `doubao_send_chat` 承载豆包链路；前端只在唯一的调用点加 3 行分支。
2. **复用旧机制，不复制旧逻辑。** 事件（`chat://delta` / `chat://tool-call` / `chat://done` / `chat://error`）、审批（`permissions::ensure_allowed`）、工具执行（`McpManager::call_with_media`）、取消（`ActiveStreams`）、插话（`QueuedInput`）全部**调用现成的**，所以前端渲染、落库、审批弹窗一行不用改。
3. **agent 能力靠"文本协议"补，而不是等平台给 `tools`。** 网页协议没有 tool_calls（已确认），所以把工具清单注入用户轮，让模型输出 ` ```nibchat-tool ` 代码块，后端在流里剥出来、当成和 OpenAI 一样形状的 `ToolCall` 执行。**协议差异被关在一个 filter 里，外面全是现成的。**

一句话概括架构：

```
                 ┌─ invoke("send_chat")        → chat.rs::run_turn   （旧，一行不改）
conversation.js ─┤
                 └─ invoke("doubao_send_chat") → doubao::turn::run   （新，独立模块）
                                                      │
                                    都发同样的事件 → chat://delta / tool-call / done / error
                                                      │
                                          前端渲染/落库/审批 完全共用
```

---

## 1. 隔离设计：怎么保证"不影响旧的 OpenAI 功能"

### 1.1 原则：旧路径「只调用，不修改」

| 文件 | 改动 | 说明 |
|---|---|---|
| `agent/chat.rs` | **仅 +12 行**（给 `ActiveStreams` 加 2 个 pub 方法，不改任何现有逻辑） | `run_turn` / `stream_once` / `send_chat` 一行不动 |
| `agent/providers/mod.rs` | **0** | OpenAI 的 SSE 与 body 构造原样保留 |
| `agent/projection.rs` | **0** | 豆包路径自己拼 body，不走全量投影 |
| `agent/permissions.rs` | **0** | 只是被调用 |
| `tools/mcp/*` | **0** | 只是被调用 |
| `app/storage.rs` | **+1 表 + 迁移函数** | 旧表、旧命令不动 |
| `agent/models.rs` | **+字段（带默认）+ 回退逻辑** | 见 §1.4 的陷阱 |
| `main.rs` | **+7 行**（注册新命令） | — |
| `src/chat/conversation.js` | **3 行**（命令名分支） | 唯一的前端改动 |
| 其他新代码 | 全部新增文件 | `agent/doubao/**` |

### 1.2 为什么用"新命令"而不是"在 send_chat 里 match"

| | 新命令 | 在 send_chat 里分支 |
|---|---|---|
| `chat.rs` 的 diff | 0 行（真正零风险） | 几十行缩进/移动，回归面变大 |
| 出问题时回退 | 前端改回 `send_chat` 即可 | 要动后端 |
| 代码审查 | 只看新增文件 | 要逐行确认旧逻辑没被改 |
| 命令清单 | 多一个 | 不变 |

代价：多一个命令、前端多一行分支。**值得。**

### 1.3 状态复用：让旧命令继续工作，同时不动旧代码

| 机制 | 现状 | 豆包路径怎么用 |
|---|---|---|
| 事件 | `conversation.js` 已按 `streamId` 过滤 | 发**同名事件**、带自己的 `streamId` → 监听器零改动 |
| 取消 | `cancel_stream` 从 `ActiveStreams` 删 id；`is_active` 查它 | 把豆包 stream_id **注册进同一个 `ActiveStreams`**，`cancel_stream` 原样就能取消；豆包循环自己查同一个集合 → 取消立刻生效 |
| 插话 | `queue_user_input` 写 `QueuedInput`；`run_turn` 每轮 drain | 豆包循环每轮开头 drain 同一个 `QueuedInput` → 插话天然可用 |
| 审批 | `permissions::ensure_allowed(&app, tool, server, args)` | 原样调用，工具名用裸名 `read_file`、server 固定 `"shell"` → 命中现有只读白名单，**v1 零审批摩擦** |
| 工具执行 | `McpManager::call_with_media(...)` | 原样调用 |
| 落库 | 前端 `finish()` → `append_message` | 不用改（助手消息由前端写，与后端无关） |

`ActiveStreams` 的内层 `Vec` 是私有的，所以要加两个方法（不改行为）：

```rust
impl ActiveStreams {
    pub fn register(&self, stream_id: &str) { /* 与现有 push 相同 */ }
    pub fn is_active(&self, stream_id: &str) -> bool { /* 与现有 is_active 相同实现 */ }
}
```
现有 `fn is_active()` 保持不动（或改成调 `is_active` 方法，二选一，我选后者以外的方式：**新增方法 + 旧函数不动**，最保守）。

### 1.4 数据隔离：两个必须提前处理的陷阱

**陷阱 1：现场 `models.json` 里已经有 `"protocol": "doubao"`**（上一轮核对时发现）。一旦给结构体加上 `protocol` 字段，**下次启动就会进豆包模式**——用户看到的就是"更新后旧功能坏了"。

处理规则（写死在代码里）：

```
effective_protocol =
    if protocol == "doubao" && doubao 配置段存在 && 已登录   → Doubao
    else                                                    → OpenAi（并在设置页提示一次）
保存时：若协议回退，把 protocol 规范化写回 "openai"
```

**陷阱 2：旧版本打开新库。** 只新增一张表，旧版本读不到它也能正常跑（`CREATE TABLE IF NOT EXISTS` 不会破坏旧表）；迁移用 `PRAGMA user_version` 做版本号，幂等可重入。

```sql
-- v0 → v1
CREATE TABLE IF NOT EXISTS provider_sessions (
  conversation_id TEXT PRIMARY KEY REFERENCES conversations(id) ON DELETE CASCADE,
  provider   TEXT NOT NULL,          -- 'doubao'
  remote_id  TEXT NOT NULL,          -- 服务端 conversation_id
  section_id TEXT NOT NULL,
  last_index INTEGER,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
PRAGMA user_version = 1;
```

**陷阱 3：`ModelConfigView` 加字段。** 只加不改名，前端老代码忽略新字段，不会崩。

### 1.5 依赖隔离：零新增 crate

签名算法（SM3 / 改造 RC4 / 自定义 base64）手写，约 250 行；`base64` 与 `uuid` 已是现有依赖；随机字节用 `Uuid::new_v4().into_bytes()` 取熵，不引入 `rand`。HTTP 复用现有 `reqwest`(rustls)。**Cargo.toml 除 `license` 外不变。**

### 1.6 回归护栏：4 个测试 + 3 条手测

| 护栏 | 内容 | 失败含义 |
|---|---|---|
| T1 | 现有 166 个 `cargo test` 全绿 | 旧逻辑被破坏 |
| T2 | `openai_body_snapshot`：给定固定会话，`build_body` 输出与冻结 JSON 全等 | 新字段泄进了旧请求 |
| T3 | `legacy_db_migrates`：造一个 v0 库 → 迁移 → 旧命令读写正常 + 新表存在 | 迁移破坏了旧库 |
| T4 | `protocol_falls_back`：无 `doubao` 段 / 未登录 → 返回 OpenAi | §1.4 陷阱 1 |
| M1 | OpenAI 模式跑一轮纯对话 + 一轮工具调用（写文件→审批→写入） | 端到端回归 |
| M2 | OpenAI 模式下设置页不出现豆包项、不弹任何新窗口 | UI 泄漏 |
| M3 | 切到豆包 → 聊两句 → 切回 OpenAI → 再聊，历史与工具都正常 | 状态污染 |

---

## 2. Agent 能力（对话形态）

### 2.1 一轮的完整流程

```
用户输入
  ↓（conversation.js 已把用户消息落库，与现在一致）
doubao_send_chat(conversation_id) → 返回 streamId
  ↓
读取 provider_sessions（conv_id/section_id/last_index）；没有就是首轮
  ↓
拼 body：文本 = [首轮? 工具清单+约定：空] + 用户原文
  ↓
POST /chat/completion（签名：a_bogus + msToken + 19 个设备参数）
  ↓
SSE：SSE_ACK(拿 conv/section) → STREAM_CHUNK/CHUNK_DELTA(文本) → SSE_REPLY_END
  ↓
文本增量 → ToolBlockFilter ─┬─ 普通文本 → chat://delta（前端照常渲染）
                            └─ nibchat-tool 块 → ToolCall{name,args}
  ↓
有 ToolCall？
  ├─ 有 → 审批(ensure_allowed) → 执行(call_with_media) → chat://tool-call(running/done)
  │        → 把结果包成 <tool_result> 作为下一条 user 轮 → 回到 POST（≤8 轮）
  └─ 无 → chat://done
  ↓
落库（前端 finish()，不改）
```

### 2.2 工具协议

模型输出格式（清单里会写明，并在每个远端会话首轮注入一次）：

````
```nibchat-tool
{"name":"read_file","args":{"path":"README.md","offset":1,"limit":120}}
```
````

- **为什么是代码块**：代码块内的内容模型几乎不改写；` ``` ` 是行首边界，增量解析简单；渲染时可以整块吞掉换成工具卡片；解析失败也只是"一段没被识别的代码块"。
- **流式处理**（`filter.rs`，一个 4 态状态机）：`Text` ⇄ `Buffering`，缓冲期间**不吐半截**，但立刻发 `chat://tool-call` 的 `phase:"parsing"`，UI 显示"正在准备调用 read_file…"，避免长时间静默。
- **回灌**：作为**下一条用户消息**（协议只能追加），格式：
  ```
  <tool_result name="read_file">
  {截断后的内容}
  </tool_result>
  ```
  多条结果按顺序拼接；单条 ≤ 8k 字符，单轮合计 ≤ 24k 字符（防上下文爆炸 + 防外发过量）。
- **修复**：JSON 不合法 → 追加一次 repair 提示（"上一个工具块不是合法 JSON：{err}，请只输出一个合法的 nibchat-tool 块"）；再失败 → 该块按普通文本展示，继续对话，不中断。

### 2.3 工具分批（这是控制风险的关键）

| 批次 | 工具 | 审批 | 说明 |
|---|---|---|---|
| **v1（P4）** | `read_file` `list_dir` `search` `read_document` | **免审批**（命中现有 `is_read_only` 白名单） | 只读三件套 + 文档解析，端到端跑通且不用碰审批 UI |
| **v2（P5）** | `write_file` `edit_file` `delete_files` `run_command` | 走现有审批弹窗 | 危险操作照旧逐次确认 |

v1 只做只读，能验证"协议、循环、解析、降级"全部正确，且**完全不需要改前端审批**——这是最快到达"能用"的路径。

### 2.4 循环控制（比 OpenAI 路径更保守）

| 参数 | 值 | 理由 |
|---|---|---|
| 最大工具轮数 | **8**（OpenAI 路径是 200） | 每轮都是一次真实远端请求，有额度与风控成本 |
| 最小请求间隔 | **1500 ms** | 同账号连打最容易触发风控 |
| 单轮外发字符上限 | 24k | 保护上下文，也保护隐私 |
| 重复调用检测 | 同 `name+args` 连续 2 次 → 中止该工具并告知 | 复用现有 `repeats_of` 思路 |
| 上下文预警 | `used/total > 85%` → UI 提示"建议新建对话" | 数据来自 `ext.context_window_usage`（白拿的 token 统计） |

### 2.5 失败与降级矩阵

| 现象 | 判定 | 处理 |
|---|---|---|
| 连接失败 / 未收到 `SSE_ACK` | 可重试 | 刷 msToken → 最多重试 2 次（此时远端没落消息，安全） |
| 已 ACK 后断流 | **不可自动重试** | 标记"回复不完整"，让用户点"继续"（发新消息，不污染会话） |
| 全程零文本 | 疑似签名失效 | 刷 token 重试 1 次；仍空 → 提示"豆包接口可能已变更"，一键切回 OpenAI |
| 401/403 或 `code=-7 login required` | 登录态过期 | 引导重新登录豆包（现有按钮） |
| 工具块格式错 | 模型问题 | repair 一次 → 失败则当普通文本 |
| 未知 SSE 事件 | 协议漂移 | 记录事件名直方图（诊断面板），未知占比 > 5% 报警；**不打断对话** |

### 2.6 前端要加的东西（就这些）

| 位置 | 改动 | 大小 |
|---|---|---|
| `conversation.js:213` | 按 `protocol` 选命令名 | 3 行 |
| `settings/model-settings.js` | "协议"下拉（OpenAI 兼容 / 豆包网页版）；选豆包时显示登录态卡片 | ~60 行 |
| `settings/layout.js` | 加协议选择 + 首次使用提示（一段文字，不用弹窗） | ~15 行 |
| `composer.js` | 豆包模式下"深度思考"三档 → 快速/专家 两档 | ~20 行 |
| 新 | 上下文用量胶囊（`composer` 工具条右侧） | ~40 行 |

审批弹窗、消息渲染、历史、附件卡片、工作目录 —— **全部不动**。

---

## 3. 模块清单

```
src-tauri/src/agent/doubao/          ← 全部新增
├── mod.rs          入口 + 命令（doubao_send_chat / doubao_cancel / doubao_probe / doubao_usage）
├── identity.rs     读登录态（复用 NibChat 现有 doubao_identity.json，字段已核对兼容）
├── sign.rs         a_bogus + msToken 刷新 + SM3/RC4/base64
├── body.rs         请求体构造（chat 形态，首轮/次轮）
├── sse.rs          事件分帧 + 5 个已知事件 + 未知事件采样
├── filter.rs       ToolBlockFilter（文本协议状态机）
├── prompt.rs       工具清单渲染 + tool_result 包装（纯函数，好测）
├── turn.rs         一轮的编排：请求 → 过滤 → 执行 → 回灌（循环/限额/取消）
└── session.rs      provider_sessions 读写

src-tauri/src/agent/chat.rs          ← +12 行（ActiveStreams 两个 pub 方法）
src-tauri/src/agent/models.rs        ← +protocol 字段、+doubao 段、+回退
src-tauri/src/app/storage.rs         ← +迁移函数、+provider_sessions 读写
src-tauri/src/main.rs                ← +7 行命令注册
src/chat/conversation.js             ← 3 行
src/settings/{model-settings,layout}.js、src/chat/composer.js ← 见 §2.6
```

---

## 4. 实施顺序（每步都能验收，不达标就停）

| 阶段 | 内容 | 工期 | 验收 |
|---|---|---|---|
| **P0 地基** | 许可证（✅已完成）、`protocol` 字段 + 回退、`provider_sessions` + `user_version` 迁移、T2/T3/T4 测试 | 2 h | `cargo test` 全绿；旧库能开；`models.json` 里那个 `doubao` 不会让应用变哑 |
| **P1 协议探针** | `identity` + `sign` + `sse` + `body` + `doubao_probe` 命令 | 4 h | 命令行发"只回复两个字：收到"，拿到文本 + `conversation_id`；事件直方图落盘 |
| **P2 单轮对话** | `turn::run`（单轮）+ `doubao_send_chat` + 事件复用 | 4 h | UI 切豆包模式能流式聊；**停止按钮真能停**；切回 OpenAI 一切正常 |
| **P3 会话与模式** | `session.rs` 落库、重启续聊、快速/专家切换、用量胶囊 | 1 d | 重启后追问"上条说了什么"能答对；用量显示与网页一致 |
| **P4 只读 agent** | `prompt` + `filter` + 只读四件套 + 循环 | 1 d | "读一下 README 前三行并总结"能自动完成，工具卡片正常 |
| **P5 写操作 agent** | `write_file`/`edit_file`/`run_command` + 审批 + 限额/间隔/取消 + 降级 | 1 d | "在 notes.md 写个 TODO 列表"能弹审批并写入；连续点两次不会重复发 |
| **P6 收尾** | 诊断面板（事件直方图/空流率/首字延迟）、README、首次提示文案 | 0.5 d | 出问题时能自己看出是"签名挂了"还是"网络挂了" |

合计 **≈ 4.5 天**。P0+P1 半天就能判断"这条路到底通不通"。

---

## 5. 数据外发：按你的判断简化

你的判断是对的：**用豆包的服务，就得把内容和豆包服务器通讯**，这跟"密钥只存在本机"不冲突——那是存储位置，这是服务边界。

所以设计上只保留**一次告知**，不做拦截：

- 设置页豆包卡片下加一段常驻说明（不用弹窗）：
  > 启用后，对话内容与工具读取到的文件片段会发送到 www.doubao.com，使用你自己的账号额度。涉及敏感内容请勿使用。

- 保留两个**安全习惯**开关（不是隐私拦截，是防手滑）：
  1. 写文件 / 执行命令默认**需要审批**（沿用现有机制，不额外开发）
  2. `read_file` 单次默认 ≤ 200 行（prompt 里已要求分段读，工具侧再加一道兜底）

不做：目录黑名单、内容脱敏、审计日志。（如果以后要分享给他人，再补。）

---

## 6. 未知项（P1/P2 会自然解决，不需提前调研）

| 未知 | 什么时候会有答案 |
|---|---|
| 专家模式的思考内容以什么形态下发（是否有独立 block） | P2 第一次用专家模式就能看到 |
| SSE 错误事件长什么样 | P2 故意断网一次 |
| `end_type` 除 1 之外的值语义 | P2/P5 会遇到 |
| 豆包会不会在文本里自发 `tool_calls` | P4 观察（若会，则是意外之喜，可直接解析） |
| 服务端对 msToken 过期的实际表现 | P2 长会话自然会遇到 |

---

## 7. 许可证与第三方边界

**已完成**：NibChat 切换为 `PolyForm-Noncommercial-1.0.0`（LICENSE 全文 + README + `package.json` + `Cargo.toml`）。这把"商业集成"的冲突解掉了。

**仍需处理的一条**：研究项目（`风控研究/rust`）声明「保留所有权利、禁止再分发」。PolyForm-NC 解决了"商业"，没解决"再分发"。三个选项，按推荐顺序：

1. **实现放独立 crate，NibChat 仓库只留 trait + stub**（推荐）
   `nibchat-doubao` 放在仓库外，`Cargo.toml` 用 `path` 引用并加进 `.gitignore`；仓库里只有 `doubao::mod` 的接口与"未安装"返回。这样 NibChat 本身可公开，协议实现留在本地。
2. **干净重写**（只把协议事实当规格，不复制源码）。发布前必须走这条；工期 +1~2 周。
3. 联系作者取得书面许可。

**我的建议**：现在做第 1 种——它让"今天的开发"和"将来的发布"都不冲突，且把实现挪出去只是移动一个目录（接口不变）。如果你确认仓库永不公开，那就直接内联，省事。

---

## 8. 明确不做（本轮）

| 不做 | 原因 |
|---|---|
| 云电脑 / 工作任务 | 你的要求；且它是托管 agent，碰不到本地文件，与"本地 agent"目标相反 |
| ~~让豆包看图~~ | **已推翻**：五步上传链路已逆出并实现，见 [doubao-attachment-protocol.md](doubao-attachment-protocol.md) |
| ~~附件直接给豆包~~ | **已推翻**，同上 |
| 多账号 / 远端会话列表 | 现有 `paths` 单配置；远端历史接口未逆向 |
| 改历史 / 重发 | 豆包只能追加；需要时"新建远端会话 + 摘要播种"（P3 可加） |
| 前端大改 | 只有 §2.6 那 5 处 |

---

## 9. 一句话风险提示

这条路的技术风险不在"能不能跑通"（P1 半天就能验证），而在**协议随时可能整段失效**。所以 P6 的诊断面板不是可选项——它决定了你是在故障当天就知道原因，还是三个月后还在猜。
