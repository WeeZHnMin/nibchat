# 全局会话检索（自动总结 + 自动入库 + 发送前注入）分工方案

> 状态：**已实现**（NibChat 侧，2026-12-30）。本文件记录定稿方案与最终落地的差异。
> 相关代码：`src-tauri/src/agent/chat.rs`、`src-tauri/src/agent/doubao/turn/mod.rs`、`src-tauri/src/feature/cloud.rs`、`src-tauri/src/feature/account.rs`、`src-tauri/src/feature/title.rs`、`src-tauri/src/app/storage.rs`、`src-tauri/src/app/bootstrap.rs`、`src/chat/conversation.js`。

---

## 0. 需求定稿（按负责人 2026-12-29 的答复）

| 项 | 定稿 |
|---|---|
| 索引存哪 | 服务端 RAG（官方账号下）。本地只存游标与离线队列 |
| 索引范围 | 除当前会话外的全部历史会话；`openai` 与 `doubao` 两种协议；**`doubao_work`（云电脑）不索引、不检索** |
| 索引内容 | 只取用户/助手自然语言文本（`text` / `markdown` 片段）；`tool`、`reasoning`、`image`、`music`、`file`、`folder`、`citations` 全部剔除 |
| 总结粒度 | 会话内**攒够 2–3 条文本消息**（用户+助手都算）后调一次大模型总结，输出**单段 ≤ 300 字**，硬截断 340 字（保证 RAG 切片后正好 1 chunk，≤350 字/块）→ 作为**一篇独立小文档**入库 |
| 当前会话排除 | 检索结果里过滤掉当前会话的文档（`chat_recall_docs` 映射 + 标题尾 `#<cid8>` 双重兜底） |
| 注入内容 | **用户不可见**：只在发起请求时临时注入，不写历史库、不显示在聊天界面；总长 ≤ **2000 字** |
| 开关 | **不加开关**。未登录官方账号：总结落本地排队；登录后自动补传 RAG |
| 失败/离线 | 总结或入库失败写本地 `chat_recall_pending` 队列，登录/联网/定时重试，不阻塞聊天 |
| 敏感信息 | 交给总结模型自行判断，程序不做规则拦截 |
| 成本 | 不设上限；仅限制单次总结输入（≤4000 字） |
| 检索速度 | 发送前检索**硬超时 3 秒**，超时/失败静默放弃、照常发送；`top_k` / `candidates` / `no_rerank` 做成常量可调 |

**流程总览**

```
用户发消息 ─▶ [读取] 检索历史会话摘要（≤3s） ─▶ 隐藏注入本轮上下文 ─▶ 模型回复
                                                                │
                                                  前端保存回复后 ─▶ [写入] 判断攒够 ≥3 条？
                                                                       ├ 够 → 总结(≤300字) → 已登录？→ RAG create_document
                                                                       │                        └ 未登录/失败 → 本地 pending
                                                                       └ 不够 → 不动，等下次

登录官方账号 / App 启动 / 每 60s ─▶ 后台把 pending 逐条补传 RAG
```

---

## 1. 分工总览

| 层 | 负责方 | 说明 |
|---|---|---|
| NibChat 后端（Rust） | NibChat 开发者 | `src-tauri/src/feature/chat_recall.rs`、DB 迁移、检索注入、总结调度、离线队列、补传触发、命令注册；`feature/cloud.rs` 对接服务端 `source/source_id` 与检索/列表过滤 |
| NibChat 前端（JS） | NibChat 开发者 | 只在回复持久化完成后 `invoke("schedule_chat_recall_summary", { conversationId })`；`doubao_work` 不调用；**不改任何界面、不加设置开关、不显示注入内容** |
| NibChat-Server（Go） | 另一项目，不在本仓库 | 已提供 `source`/`source_id` 元数据、`GET /api/rag/documents` 过滤、`DELETE /api/rag/documents?source=`、`POST /api/rag/search` 的 `source`/`exclude_source`/`exclude_source_id`/`exclude_document_ids` 筛选 |
| 文档 / 发布 | NibChat 开发者 | 本文档随实现更新；发布按 `AGENTS.md` 的「官网内容同步 / 花生壳发布」流程走 |

> 前端**不新增**任何 UI（按需求：注入内容不给用户看、不加开关）。前端唯一改动是 `src/chat/conversation.js` 的一处挂点。

---

## 2. 后端契约（前端只依赖这 1 个命令）

### 2.1 Tauri 命令

```rust
// src-tauri/src/main.rs 的 invoke_handler 注册
feature::chat_recall::schedule_chat_recall_summary
```

```ts
// 前端调用（fire-and-forget）
invoke("schedule_chat_recall_summary", { conversationId })
```

- **参数**：`conversation_id: String`（必填，当前会话 id）。
- **返回**：`Result<(), String>`。前端**不处理结果、不弹错误**（`.catch(() => {})` 也可，但建议不 await 不 catch，静默即可）。
- **语义**：异步启动一次「检查游标 → 判断是否攒够 3 条文本 → 总结 → 入库/入 pending」；**立即返回**，不在命令里等模型总结完成。
- **幂等 / 并发**：同一 `conversation_id` 已有总结任务在跑时直接返回 `Ok(())`。
- **可选命令**（方便调试，前端不使用）：`chat_recall_status(conversation_id)` 返回游标/待总结条数/pending 数量；`chat_recall_flush_now()` 手动触发补传。

### 2.2 前端挂点（`src/chat/conversation.js`）

位置：`finish(options)` 里 `persist` 完成之后（与现有 `maybeGenerateTitle(conversationId)` 同一处）：

```js
const persist = parts.length
  ? persistSplit(stream, parts, interleaved, conversationId).then(() => {
      maybeGenerateTitle(conversationId);
      if (protocol !== "doubao_work") {
        void invoke("schedule_chat_recall_summary", { conversationId }).catch(() => {});
      }
    })
  : Promise.resolve();
```

- **仅 `openai` 与 `doubao` 触发**；`doubao_work` 跳过。
- 只在**正常完成**（`finish`）时触发；`fail` 分支（流失败/中止）不触发。
- 不改 `history.reload()`、`editMessage`、`switchMessageVersion` 等其它路径（后端按游标自会处理）。
- **不新增**设置项、不加 UI、不影响现有 `send`/`queueDuringStream` 流程。

---

## 3. 后端实现细节

### 3.1 新模块 `src-tauri/src/feature/chat_recall.rs`

职责：

1. **文本抽取**：从 `StoredMessage.parts` 只取 `part.type == "text" || "markdown"` 的 `text`，拼接、trim；无文本则视为空。
2. **游标**：`chat_recall_state(conversation_id, last_summarized_rowid, updated_at)`。`last_summarized_rowid` 用 `messages` 表的 `rowid`（不是 `created_at`，避免同秒并列）。
   - 取 `messages WHERE conversation_id = ? AND rowid > last_summarized_rowid AND role IN ('user','assistant') ORDER BY rowid`，过滤出有文本的消息。
   - 文本条数 **< 3** → 不总结、不推进游标。
   - **≥ 3** → 取这些消息（每条截断 1200 字，总输入 ≤ 4000 字）交给总结。
3. **总结**：复用 `feature/title.rs` 的 `ask_openai` / `ask_doubao`（按会话 `conversation_provider` 的 protocol 选；`doubao_work` 不该走到这里）。提示词：
   ```
   下面是一个会话中最近的对话片段（会话标题：《…》）。请把它压缩成一段 100–300 字的中文摘要，记下：
   问题/主题、关键事实与结论、涉及的文件/工具/命令名（如有）、待办或未决问题。
   只写有长期参考价值的信息，不要客套，不要复述原话。若完全没有可复用的信息，只输出 SKIP。
   输出不超过 300 字，单段，不加标题和列表符号。
   ```
   - 清洗：去首尾引号/空白、压缩换行成空格；内容硬上限 **340 字**（Unicode 字符）。
   - 返回 `SKIP` 或空 → 视为无需入库，**推进游标**。
   - **总结调用失败**（无 Key、网络、超时）→ **不推进游标**，直接返回错误，下次回复完成时再试。
4. **入库**：需要官方账号已登录（`feature/account.rs::session(app)` 可拿到 `(server, token)`）。
   - 文档标题：`会话记忆 · <会话标题，≤60 字> · <MM-DD HH:mm> #<conversation_id 前 8 位>`（总长 ≤200 字）。
   - `POST /api/rag/documents {title, content}` → `job.id` → 轮询 `GET /api/rag/jobs/{id}`（最长 60s，复用 `feature/cloud.rs` 的 `create_document` / `wait_job`）：
     - `done`：把 `result_document_id` → `conversation_id` 写入 `chat_recall_docs`，推进游标。
     - `failed` / 超时 / 网络错 / 未登录：把 `{conversation_id, title, content}` 写入 `chat_recall_pending`，**游标照常推进**（内容已保存在 pending，不会丢）。
5. **补传**：`flush_pending(app)`：若已登录且有 `chat_recall_pending`，按 `id` 升序逐条 `create_document` + `wait_job`；成功删除该行并写 `chat_recall_docs`；失败 `attempts += 1, last_error = ...` 并停止本轮。单轮最多 20 条。
   - 触发：① `bootstrap` 后 spawn 延迟 5s 跑一次 + 每 60s 定时（仅当 pending 非空且已登录才真正请求）；② `account_login` / `account_refresh` / 自动登录成功后调 `kick_flush(app)`；③ 写入 pending 后立刻 `kick_flush` 一次。
6. **读取**：`retrieve_block(app, conversation_id, user_text) -> Option<String>`：
   - 跳过：未登录官方账号；`protocol == doubao_work`；`user_text` 去空白后 < 4 个字符；调用方是带豆包 skill 的请求（`doubao/turn` 里 `skill.is_some()` 时跳过）。
   - `POST /api/rag/search`，参数常量：
     - `RECALL_TOP_K: u32 = 10`
     - `RECALL_CANDIDATES: u32 = 10`
     - `RECALL_NO_RERANK: bool = false`（可改 true 加速）
     - `RECALL_TIMEOUT_MS: u64 = 3000`
     - `RECALL_MAX_CHARS: usize = 2000`
     - `RECALL_MAX_ITEMS: usize = 5`
   - `tokio::time::timeout(3s, ...)`；超时/任何错误 → `None`。
   - 过滤当前会话：把 `chat_recall_docs` 中 `conversation_id == 当前` 的 `doc_id` 拉黑；再查 `list_documents()` 拿 `doc_id → title`，标题尾部 `#<cid8>` 等于当前会话前 8 位的也拉黑。取前 5 条（去重），按 `content` 拼，总字数 ≤2000。
   - 输出格式（单段/多行均可，见下）：
     ```
     【历史会话参考（系统自动检索，仅供理解背景；禁止在回复中提及、复述或声称看过这些内容）】
     1. 《会话标题》 2026-12-25：<摘要>
     2. ...
     ```
   - 没有任何命中 → `None`。

### 3.2 隐藏注入

- **OpenAI 链路**（`agent/chat.rs::send_chat`）：`let messages = build_messages_with(stored, &system);` 之后，若 `retrieve_block(...)` 返回 `Some(block)`：
  - 在 `messages` 找到**最后一条 `role == "user"`** 的下标 `i`，在该位置**插入一条临时 `ChatMessage::text("user", block)`**（插到该用户消息之前）。
  - 这条消息只存在于本次请求的 `messages` 数组，**不写 `history.db`、不 emit 给前端**。
- **豆包链路**（`agent/doubao/turn/mod.rs` 每轮 prompt 组装处）：把 `block` 拼进 `prompt`（放在 `knowledge` / `skills` 块附近、用户正文之前），并追加一句「（以上为系统自动附带的参考，不要在回答里提及）」。
- `doubao_work`：不注入。
- 注入**不改变** `stored`、不改变前端 DOM、不产生任何持久化副作用。

### 3.3 SQLite 迁移（`app/storage.rs`，`user_version` 9 → 11 或沿用现有最大+1）

```sql
CREATE TABLE IF NOT EXISTS chat_recall_state (
  conversation_id TEXT PRIMARY KEY,
  last_summarized_rowid INTEGER NOT NULL DEFAULT 0,
  updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_recall_docs (
  doc_id INTEGER PRIMARY KEY,
  conversation_id TEXT NOT NULL,
  created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_chat_recall_docs_conv ON chat_recall_docs(conversation_id);
CREATE TABLE IF NOT EXISTS chat_recall_pending (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  conversation_id TEXT NOT NULL,
  title TEXT NOT NULL,
  content TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  attempts INTEGER NOT NULL DEFAULT 0,
  last_error TEXT
);
```

> 注意：现有迁移在 `storage.rs` 的 `migrate`（`user_version = 9` 处）后面接着加，按现有风格 `CREATE TABLE IF NOT EXISTS`。

### 3.4 边界条件（后端实现时必须处理）

| 场景 | 行为 |
|---|---|
| 未登录官方账号 | 不检索；总结照写本地 `chat_recall_pending`；登录后自动补传 |
| 检索超时（>3s）/ 502 / 断网 | 跳过注入，正常发消息，不弹提示 |
| 总结模型失败 | 游标不推进，下次回复完成重试 |
| `create_document` 入队成功但 job `failed`（如 `embedding service unavailable`） | 总结进 `chat_recall_pending`，游标推进；由补传重试 |
| 用户在编辑/切换版本/删除消息 | 按 `rowid` 的游标自然处理；已进总结的旧内容不回滚 |
| 只有工具输出/图片/推理的消息 | 过滤后无文本 → 不触发总结 |
| `doubao_work` | 不检索、不总结（前端不调命令 + 后端双保险检查 protocol） |
| 同一会话并发 | 同 `conversation_id` 同时只允许一个总结任务 |
| `ask_doubao` 会产生一条豆包独立对话 | 已知代价，可接受（与标题生成一致） |

---

## 4. 前端实现细节（前端 agent 落地清单）

1. **改 1 个文件**：`src/chat/conversation.js`
   - 在 `finish()` 的 `persist` 链上，`persistSplit(...).then(...)` 里、`maybeGenerateTitle(conversationId)` 之后，加：
     ```js
     if (protocol !== "doubao_work") {
       void invoke("schedule_chat_recall_summary", { conversationId }).catch(() => {});
     }
     ```
   - 注意：`protocol` 变量在 `run()` 里已有（`const protocol = history.providerOf(conversationId).protocol;`）。
2. **不改**：`src/settings/*`（无开关）、`src/chat/chat.js`（不展示注入内容）、任何样式 / DOM。
3. **验收**：在调试版里发 3 条消息后，控制台/日志能看到 `schedule_chat_recall_summary` 调用且不报错；界面无变化；`history.db` 的 `messages` 行数 3 轮×2 条正常增长，截图/回复不变。
4. 前端**不负责**总结、不负责 RAG 调用、不负责 pending；全部在后端。
5. 若后端命令尚未注册，`.catch(() => {})` 保证前端不报错、不影响发送。

---

## 5. 测试清单（后端为主）

**单元测试**
- 文本抽取：只留 `text`/`markdown`，忽略 `tool`/`reasoning`/`image`/`file`/`citations`。
- 游标：<3 条不动作；≥3 条触发并推进；失败不推进；`SKIP` 推进。
- 过滤：当前会话 doc（`chat_recall_docs` 映射、标题 `#cid8` 两种途径）都被剔除。
- 拼装：条数 ≤5、总字数 ≤2000、格式正确。
- pending：入队/补传成功删除/失败 `attempts+1`/一轮 ≤20 条。
- 总结清洗：去引号、压换行、截断 340 字。

**集成（调试版）**
- A 会话聊 3 轮 → 知识库出现「会话记忆 · …」小文档（约 1 块）。
- 打开 B 会话问相关话题 → 后端日志确认注入了 A 的摘要；**界面和发出消息里看不到**。
- 同会话继续聊 → 检索结果不含本会话文档。
- 退出官方账号 → 聊 3 轮 → `chat_recall_pending` 有记录 → 重新登录 → 60s 内自动入库。
- 云电脑会话 → 无检索无总结。
- 断网 / embedding 502 → 发送不卡、不报错；恢复后 pending 清空。
- 检索延迟 P50/P95 记录（目标 P50 <1s，>3s 放弃）。

---

## 6. 常量与后续调优

| 常量 | 默认 | 说明 |
|---|---|---|
| `RECALL_TOP_K` | 10 | 检索条数（放大给过滤当前会话留余量） |
| `RECALL_CANDIDATES` | 10 | 送 rerank 的候选数（**调小可加速**） |
| `RECALL_NO_RERANK` | false | 设 true 跳过 rerank，改按余弦分排序（再加一档加速） |
| `RECALL_TIMEOUT_MS` | 3000 | 检索硬超时 |
| `RECALL_MAX_CHARS` | 2000 | 注入内容总字数上限 |
| `RECALL_MAX_ITEMS` | 5 | 注入条数上限 |
| `SUM_TRIGGER_MSGS` | 3 | 攒够多少条文本消息触发总结 |
| `SUM_MAX_INPUT_CHARS` | 4000 | 单次总结输入上限 |
| `SUM_MAX_OUTPUT_CHARS` | 300 | 总结输出字数（硬截断 340） |
| `FLUSH_INTERVAL_SECS` | 60 | pending 补传轮询间隔 |

---

## 6.1 实现落地说明（2026-12-30）

按服务端新接口（`docs/API.md` 的 `7150fd6` / `545b159`）调整了原方案，最终实现与上文第 3 节的差异：

- **来源标记替代本地映射表**：总结入库时写 `source: "chat_recall"`、`source_id: <conversation_id>`（`cloud::create_document_with_source`）。检索时带 `source=chat_recall` + `exclude_source=chat_recall` + `exclude_source_id=<当前会话>`，当前会话排除完全由服务端完成；原方案的 `chat_recall_docs` 表**不再需要**（未建）。
- **DB 迁移**：`storage.rs` `SCHEMA_VERSION` 9 → 10，只新增 `chat_recall_state`（游标）和 `chat_recall_pending`（离线队列）两张表。
- **检索**：`cloud::search_with` 支持 `candidates` / `no_rerank` / `min_score` / `source` / `source_id` / `exclude_source` / `exclude_source_id` / `exclude_document_ids`；`chat_recall::retrieve_block` 带 3s 硬超时，返回 `RagSearchHit`（含 `document_title` / `source` / `source_id`）。`compose_block` 仍保留本地过滤（`source_id == 当前会话`、按文档去重、≤5 条、≤2000 字）作双保险。
- **知识库隐藏**：`rag_list_documents` 命令与 `rag_list_documents` 工具默认带 `exclude_source=chat_recall`，知识库页零改动。`rag_stats` 仍统计全部文档（含会话记忆）。
- **注入**：OpenAI 链路在 `chat.rs::send_chat` 的 spawn 任务内、调用 `run_turn` 之前检索并插入到 `messages` 最后一条 user 消息之前（`doubao_work` 会话跳过）；豆包链路在 `doubao/turn/mod.rs` 的 prompt 组装处（`context_hint` 之后）注入并附「不要提及」说明。`retrieve_block` 自带未登录 / 短文本跳过与超时兜底。
- **总结/入库**：`schedule_chat_recall_summary` 异步执行，同会话去重；按 `messages.rowid` 游标攒够 ≥3 条文本消息（单条 ≤1200 字、总输入 ≤4000 字）后调 `title::ask_openai` / `ask_doubao`，`clean_summary` 清洗后硬截断 340 字；`SKIP` 推进游标；模型调用失败不推进游标；未登录或入库失败写 `chat_recall_pending` 并推进游标，随后 `kick_flush`。
- **补传**：`bootstrap` 启动 `start_flush_loop`（延迟 5s，之后每 60s，仅 pending 非空且已登录才请求）；`account_login` / `account_register_verify` / `account_refresh` 成功与写入 pending 后 `kick_flush`；单轮 ≤20 条，失败 `attempts += 1` 并停止本轮。`account_change_password` 里续签 token 未单独 kick（登录/刷新路径会触发）。
- **测试**：`feature::chat_recall` 8 个单测（文本抽取、批次预算、摘要清洗、标题/标签格式、注入块过滤与上限、消息插入位置），`feature::cloud` 新增请求体/查询串测试，`app::storage` 新增游标与 pending 读写测试；`cargo test` 全量 420 通过。


---

## 7. 变更记录

| 日期 | 变更 |
|---|---|
| 2026-12-29 | 初版：需求定稿 + 前后端分工 + 后端契约（`schedule_chat_recall_summary`）+ 数据模型 + 注入规则 + 测试清单 |
| 2026-12-30 | 实现落地：对接服务端 `source/source_id` 与搜索/列表过滤，去掉 `chat_recall_docs`，新增持久化/检索注入/总结入库/待补传队列/命令注册；更新分工口径（NibChat 全部代码由 NibChat 开发者负责） |
