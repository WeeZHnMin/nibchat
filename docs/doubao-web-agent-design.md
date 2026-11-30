# NibChat × 豆包网页版：对话 + 本地 Agent 设计方案

> **状态：范围已收窄。** 本轮只做**纯对话形态 + 本地工具 agent**，云电脑（work）与附件上传推迟。落地计划与隔离设计见 [doubao-chat-agent-plan.md](doubao-chat-agent-plan.md)；本文保留为协议事实与背景参考，其中 §6（云电脑）与 §10（附件边界）属于后续阶段。
>
> ⚠️ **§10 的附件结论已被推翻**：上传链路后来逆出来了并已真机跑通，见
> [doubao-attachment-protocol.md](doubao-attachment-protocol.md)。本文凡写「上传不存在 / 没有上传链路」
> 的段落（§62、§106 C4、§420–421、§437）都只反映当时的认知。
> 许可证已切换为 PolyForm-Noncommercial-1.0.0，本文 §7 的许可分析部分已被取代（保留原因说明）。

> 输入材料：`C:\Users\34619\Desktop\技术书籍与文档\研究豆包\风控研究\rust`（协议复现 crate，1 143 行核心 + docs/11 篇实测文档）
> 基线：NibChat `master@83499f2`，Rust 7 891 行 / 前端 6 443 行
> 结论口径：**协议事实**＝读代码或读实测文档确认；**判断**＝我的工程意见；**未确认**＝必须抓包验证才能定。

---

## 0. 结论先行

### 三条判断

**① 把豆包接成"provider"，不要接成"工具"。** 用户要的是"网页版对话"，那就必须进聊天主链路（历史、流式、审批、附件卡片）。做成工具只能一问一答，接不进会话。

**② 真正的难点是"没有工具调用"，不是"签名难"。** 网页协议**没有** `tools` 字段、**不会**回 `tool_calls`（全文 grep 零命中）。所以"豆包当大脑 + 本地工具当手脚"必须靠**提示词级工具协议**：把工具清单写进用户轮，让模型输出约定格式的代码块，我们在流里把它剥出来当 `ToolCall` 执行。这是本方案的技术核心，也是唯一能让"本地智能体"成立的路径。

**③ 云电脑（工作任务）是"另一个产品"，不是"更强的对话"。** 它是 `agent_mode=1` 的托管 agent：在云端跑、能出文件、碰不到本地文件。适合当"重活外包"工具，不适合当本地 agent 的手脚。

### 推荐形态

```
NibChat 会话
├─ provider = openai   （现状，不动）
├─ provider = doubao   （新增，一等公民）
│   ├─ 形态 chat（agent_mode=2）：快速 / 专家 → 纯对话 + 本地工具协议
│   └─ 形态 work（agent_mode=1）：云电脑 → 作为工具 doubao_cloud_task 暴露给本地 agent
└─ 两者共用同一套工具执行/审批/落库/事件
```

### 一句话风险

这条路能跑通，但它是**走在别人家未公开接口上**：签名常量硬编码、上下文在服务端、错误只有"空流"一种表现，且研究项目本身**保留所有权利、禁止再分发与商业集成**。这三件事必须在动工前就有答案（§7）。

---

## 1. 我们从研究项目里拿到了什么

### 1.1 协议事实速查（全部有代码坐标）

| 维度 | 事实 | 来源 |
|---|---|---|
| 端点 | `POST https://www.doubao.com/chat/completion` —— **对话 / 云电脑 / 图片 / 音乐视频全是这一个** | `chat.rs:11-12,715` |
| 鉴权 | 用户网页 cookie（28 项，含 HttpOnly `sessionid`）+ 设备指纹模板 + `msToken` | `chat.rs:52-62` |
| 签名 | query 21 个设备参数 + `msToken` 参与 `a_bogus`；`a_bogus` 每次重算 | `chat.rs:677-711,719-726` |
| 请求体 | 顶层 5 键：`client_meta` / `messages` / `option` / `user_context` / `ext` | `chat.rs:389-395` |
| **消息体** | `messages` **永远只有 1 条**，且只有 `block_type=10000` 文本块 | `chat.rs:228-243` |
| **上下文** | 服务端持有；客户端只回传 `conversation_id` + `last_section_id` + `last_message_index` | `chat.rs:209-226` |
| **系统提示词** | **没有 system role**，也没有任何等价字段 | 同上 |
| **工具调用** | 请求无 `tools`，响应不解析 `tool_calls`（`_ => {}` 丢弃未知事件） | `chat.rs:1031` |
| SSE 事件 | `SSE_ACK` / `STREAM_MSG_NOTIFY` / `STREAM_CHUNK` / `CHUNK_DELTA` / `SSE_REPLY_END` | `chat.rs:949-1034` |
| 结束判定 | **没有**结束哨兵；靠 TCP EOF；`end_type` 不参与终止 | `chat.rs:857-862,1021-1030` |
| 内容块 | `10000` 文本 / `10020` 文件 / `2074` 图片 / `10075` 音乐 | `chat.rs:231`, `media.rs:334`, `image.rs:29` |
| 两种形态 | chat：`agent_mode=2`,`mode_id="1"`,`need_deep_think=0/3`；work：`1`,`"3"`,`9` | `chat.rs:245-357`, `work.rs:208-274` |
| 模型表 | chat 2 个（快速 `0` / 专家 `3`）；work 16 个（自动 `9` + 15 个具体键） | `models.rs:22-45` |
| 配额 | `POST /alice/commerce/sale/subscription/quota/summary/`（空 body，同样签名） | `quota.rs:4-32` |
| 上下文用量 | 服务端下发 `ext.context_window_usage`：`system_prompt` / `messages` / `skills` / `tools` / `total_window_size` | `chat.rs:416-456`, `quota.rs:299-342` |
| 超时/重试 | 300 s 总超时；2 次尝试；**只在"一个 chunk 都没吐"时**刷 token 重试 | `chat.rs:750,1037-1059` |
| 取消 | **不存在**（无 stop/cancel 符号） | 全仓 grep |
| 上传 | **不存在**（无 upload/multipart/PUT，`messages` 无附件块） | 全仓 grep |

一个很有信息量的数字：服务端下发的 `context_window_usage.tools = 30497`。说明**豆包自己有约 3 万 token 的工具定义**（联网/搜索/图片/代码等）。这带来一个必须设计的事实：**我们的工具协议是在跟它自带的工具竞争注意力**。

### 1.2 三个已确认的实现缺陷（照抄会踩）

| 缺陷 | 后果 | 位置 |
|---|---|---|
| `extract_file_blocks` 逐行 `strip_prefix("data:")`，但 `handle_event` 传进去的是已剥前缀的纯 JSON | **`take_files()` 恒为空** → 云电脑产出永远拿不到 | `media.rs:385-396` vs `chat.rs:870-883` |
| `new_conversation()` 不清 `last_context/last_images/last_files` | 新会话能看见旧会话的图/用量 | `chat.rs:584-589` |
| `refresh_token()` 只回写磁盘、不更新内存 `identity` | query 里新 token、Cookie 里旧 token，可能自相矛盾 | `chat.rs:609-633` |

另有两条行为要在集成时改掉：重试会重新生成 `local_message_id`/`unique_key` 并在**同一会话里再发一条**（会话污染 + 重复计费）；未知事件（含真正的错误事件）被静默丢弃。

### 1.3 现场核对：NibChat 现有登录态**已经兼容**（省掉一整块工作）

我把 NibChat 自己登录脚本产出的 `%USERPROFILE%\NibChat\doubao_identity.json` 与研究 crate 的访问器逐项对照（只查键名与长度，不动内容）：

| 研究 crate 需要 | NibChat 现场文件 | 结论 |
|---|---|---|
| `user.bot_id` | `user.bot_id` 存在 | ✅ |
| `device.user_agent` | 存在（111 字符） | ✅ |
| `device.<21 个 query 参数>` | 22 个键：`aid/real_aid/region/sys_region/language/tz_name/os/device_platform/doubao_device_platform/web_platform/pkg_type/samantha_web/use_olympus_account/version_code/pc_version/doubao_pc_version/web_id/tea_uuid/device_id/web_tab_id/fp` | ✅ **一个不缺** |
| `cookies{}` | 31 项 | ✅ |
| `xmst`（msToken） | 172 字符 | ✅ |
| `fingerprint`（mssdk 用的设备指纹） | `nWID` + `wID` 两层，`nWID` 13 个键 | ✅ 与研究项目 `config/fingerprint_template.json` **同构** |
| `captured.msToken` | 存在 | ✅ |

两条推论，都很实用：

1. **不需要重做登录**：现有"登录豆包"按钮产出的文件直接能用，M0 探针可以立刻跑。
2. **msToken 自动刷新可用**：研究 crate 的刷新要读 `config/fingerprint_template.json`，而 NibChat 把同构指纹直接内嵌在 identity 里 → 集成时改成"从 identity 的 `fingerprint` 字段取"，不用额外维护模板文件。

一个必须注意的点：UA 必须**三处一致**（HTTP 头 / `Abogus::new(ua)` / mssdk 刷新），任何一处用默认值就会自相矛盾。

---

## 2. 五条硬约束（它们决定了架构形状）

| # | 约束 | 对设计的直接后果 |
|---|---|---|
| C1 | 没有 system role | 工具清单/行为约定必须塞进**用户轮**；每个远端会话第一条消息要带完整清单，后续带短提醒 |
| C2 | 上下文在服务端，只能追加 | NibChat 的"全量 projection"必须分叉；**历史只能追加，不能编辑/重发**；会话状态必须落库 |
| C3 | 没有 `tool_calls` | 必须自建**文本协议**（格式、流式过滤、解析、repair、降级） |
| C4 | 没有上传链路 | **附件不能"给模型看"**；但本地工具能读文件 → 反而绕开了这个缺陷（见 §5.3 的隐私代价） |
| C5 | 签名/指纹/版本全是硬编码常量 | 协议随时整段失效，且失效信号是"空流"；必须内建**漂移检测**与**降级到 OpenAI provider** |

---

## 3. 三种接入形态（先选这个）

| | A. 一等公民 provider | B. MCP 工具（旁路） | C. Sidecar 子进程 |
|---|---|---|---|
| 做法 | 在 `agent/providers` 里加 `doubao` 分支，直接产出 `chat://delta` | 写一个 `doubao-mcp` 小可执行文件，暴露 `ask/cloud_task/image` 三个 MCP 工具，用现有 MCP 客户端调 | 打包 `doubao.exe`，前端 `Command::sidecar` + JSON stdout |
| 复用现有代码 | 需要 refactor provider 抽象 | **零 refactor**，`mcp/mod.rs` 现成 | 需要改造 CLI 输出为 JSON |
| 流式进聊天区 | ✅ 原生 | ❌ 工具结果只能整段返回 | ⚠️ 要自建 IPC 协议 |
| 会话/历史一体化 | ✅ | ❌ 每次都是"工具调用" | ❌ |
| 工期 | 2~3 周 | **2~3 天** | 1 周 |
| 适合 | 产品形态 | **验证需求 + 立刻能用** | 不想碰 Rust 依赖时 |

**建议：B 先行、A 收口。** 先用 MCP 旁路把 `ask` 和 `cloud_task` 跑起来（不改 NibChat 主链路，1~2 天就能验证"豆包能不能稳定回话、云电脑能不能出文件"），验证通过后再做 A，把对话搬进主链路。B 还能顺手验证一件事：**用户到底更想要"聊天里选豆包"还是"让 agent 顺手问一句豆包"**——这两个需求的产品形态完全不同。

---

## 4. 方案 A：豆包作为一等公民 provider

### 4.1 Provider 抽象要改成什么样

现状：`providers::stream_chat(cfg, messages, specs, cb)` 只有 OpenAI 一种实现，返回 `Vec<ToolCall>`。

改成一个 trait，让"工具从哪来"和"结果怎么回灌"由 provider 自己决定：

```rust
pub trait Provider: Send + Sync {
    /// 一轮流式请求。事件通过 sink 推出（Delta/Reasoning/ToolCallRunning/Usage）。
    async fn stream(&self, req: &TurnRequest, sink: &mut dyn EventSink) -> Result<TurnOutcome, ProviderError>;
    /// 把工具结果写回上下文：OpenAI 追加 role:"tool"；豆包拼一条新的 user 轮。
    async fn apply_tool_results(&self, state: &mut TurnState, results: &[ToolResult]) -> Result<(), ProviderError>;
}
```

`TurnOutcome` 统一成：

```rust
struct TurnOutcome {
    text: String,
    tool_calls: Vec<ToolCall>,       // ← 豆包由文本协议解析而来，形状与 OpenAI 完全一致
    usage: Option<Usage>,            // ← 豆包能从 context_window_usage 白拿，OpenAI 路径仍是 None
    finish: FinishReason,            // Stop | ToolCalls | Length | Interrupted | Error
}
```

**关键收益**：`run_turn` 的后半段（重复检测、审批、执行、媒体 sink、事件、`wrap_up`）**一行都不用改**——只要 provider 把"文本协议解析出的调用"包装成同样的 `ToolCall`。这是整份设计里最省事的一刀。

`projection.rs` 也要分叉：

```rust
fn build_request(provider: &ProviderKind, stored: &[StoredMessage], session: &ProviderSession) -> TurnRequest
//   OpenAi  → 现有 build_messages()（全量）
//   Doubao  → 只取"最后一条 user 消息" + session 里的 (conv_id, section_id, last_index)
```

### 4.2 会话状态持久化（必须做，否则重启即失忆）

新增表（`storage.rs`，用 `user_version` 做迁移——这个迁移机制现在还没有，顺手补上）：

```sql
CREATE TABLE provider_sessions (
  conversation_id TEXT PRIMARY KEY REFERENCES conversations(id) ON DELETE CASCADE,
  provider        TEXT NOT NULL,      -- 'doubao'
  form            TEXT NOT NULL,      -- 'chat' | 'work'
  remote_id       TEXT NOT NULL,      -- conversation_id
  section_id      TEXT NOT NULL,
  last_index      INTEGER,
  model_key       TEXT,
  created_at      INTEGER NOT NULL,
  updated_at      INTEGER NOT NULL
);
```

**漂移规则**（写进产品行为，不是实现细节）：

| 用户动作 | 处理 |
|---|---|
| 继续聊 | 追加，正常 |
| 新建对话 | 新建 `provider_sessions` 行 |
| 切换形态 chat↔work | **必须换远端会话**（`conversation_id` 不通用，研究文档已实测） |
| 编辑/删除历史消息、重发 | 远端无法回滚 → **新建远端会话**，用本地历史做一次摘要播种（`projection` 生成"以下是此前的对话摘要…"） |
| 切换模型（快速↔专家） | 不影响远端会话（只改 5 个字段），可以直接切 |
| 远端会话被服务端清理 | 识别到 `conversation_id` 相关错误 → 自动 reconversation + 播种，并在 UI 提示"上下文已重建" |

**必须写在 UI 上的限制**：豆包模式是"只追加"的，改历史会丢上下文。

### 4.3 前端改动（比想象的小）

| 位置 | 改动 |
|---|---|
| `settings/model-settings.js` | 加"协议"选择：`OpenAI 兼容` / `豆包网页版`；选豆包时隐藏 baseUrl/apiKey，显示登录态卡片（复用现有 `doubao-settings.js`） |
| `models.json` | 加 `protocol` 字段——**现场配置里已经出现 `"protocol": "doubao"`**，正好接上（现在结构体不认识，会被静默丢弃） |
| `composer.js` 模式按钮 | 豆包模式下"深度思考"三档 → 改为"快速 / 专家"两档；云电脑模式再显示模型下拉（16 个） |
| `chat.js` | 图片卡片已支持（`image` part），豆包自己出的图直接走这条；新增"文件产物"卡片（`FileBlock` → 复用 `file` part + `openUrl`） |
| `approval-dialog.js` | 零改动（工具名仍是 `shell__read_file`） |
| 新增 | 顶栏配额胶囊：`used / total_window_size`（百分比 + 悬停明细，数据来自 `context_window_usage`）；"本地文件内容将发送到豆包"的首次确认 |

---

## 5. 方案 A 的核心：提示词级工具协议

### 5.1 为什么是这个格式

要求四条：① 流式可增量识别；② 模型不会改写内部内容；③ 能和我们现有的 markdown 渲染共存；④ 出错可检测。

选 **fenced code block + 语言标记 `nibchat-tool`**：

````
```nibchat-tool
{"name":"read_file","args":{"path":"src/main.rs","offset":1,"limit":120}}
```
````

理由：代码块内的内容模型几乎不改写；``` 是行首边界，增量解析简单（一个状态机 30 行）；渲染时可以整块吞掉换成工具卡片；失败时也只是"一段没被识别的代码块"，不会把回答搞坏。备选 `<nibchat-tool>` XML 作为 fallback（有些模型更听 XML）。

### 5.2 注入什么（每个远端会话只注入一次）

第一条用户消息前挂一段固定前缀（约 700~900 token，实测可接受）：

```
【NibChat 本地工具约定 v1】
你正在一个本地桌面应用里工作，可以调用用户机器上的工具。
需要调用工具时，只输出如下格式的代码块（语言标记必须是 nibchat-tool，内容是一行 JSON）：

```nibchat-tool
{"name":"read_file","args":{"path":"相对路径","offset":1,"limit":120}}
```

规则：
1. 一次可以输出多个代码块，按顺序执行。
2. 不要在代码块外重复 JSON；不要用 json/其他语言标记。
3. 执行结果会以 <tool_result name="read_file">…</tool_result> 发给你，再决定下一步。
4. 不需要工具时，直接用自然语言回答，不要输出 nibchat-tool 块。
5. 只能用下面这些工具；不要用你自己的联网搜索/绘图/代码执行来代替它们。
6. 文件内容属于用户隐私：只读需要的片段（用 offset/limit），不要整文件倾倒。

可用工具：
- read_file(path, offset?, limit?)  读文本文件，返回带行号；单次 ≤200 行
- write_file(path, content)         覆盖写入
- edit_file(path, old_text, new_text) 唯一匹配替换
- list_dir(path?)                   列目录
- search(pattern, path?, regex?)    搜文件内容
- run_command(command, cwd?)        执行 PowerShell，30s 超时
```

后续轮次只发短提醒（约 60 token）：`（继续：需要工具时用 nibchat-tool 代码块；否则直接回答。）`

### 5.3 流式过滤器（这是最容易写错的地方）

```
ByteStream → SSE 分帧 → 文本增量 → ToolBlockFilter → ├─ Text(delta) → chat://delta
                                                      ├─ ToolIntent{name,args} → 解析成 ToolCall
                                                      └─ (代码块本身永不进 UI)
```

状态机四态：`Text` →（遇到行首 ```nibchat-tool）→ `Buffering` →（遇到行首 ```）→ `Text`，块内容送 JSON 解析。

要点：

- **缓冲期间不能吐半截**，但也不能静默太久 → 发 `chat://tool-call` 的 `phase:"parsing"`，UI 显示"正在准备调用 read_file…"（复用现有卡片样式）。
- 解析失败一次 → 追加一条 repair 提示（"上一个工具块不是合法 JSON：{err}。请只输出一个合法的 nibchat-tool 块。"），同一轮内重试 1 次；再失败 → 该块降级为普通文本显示给用户，继续对话。
- 允许 `args` 缺失（默认 `{}`），但 `name` 必须在白名单里，否则回 `未知工具`。

### 5.4 循环怎么跑（复用 `run_turn`）

```
for round in 0..MAX_TOOL_ROUNDS_DOUBAO(=12) {
    outcome = provider.stream(turn).await?          // 文本 + 解析出的 tool_calls
    if outcome.tool_calls.is_empty() { return Ok(()) }        // 终态
    for call in outcome.tool_calls {                          // 串行，沿用现状
        emit(tool-call running)
        permissions::ensure_allowed(...)                       // 审批零改动
        result = mcp.call_with_media(...)                      // 工具执行零改动
        emit(tool-call done)
    }
    provider.apply_tool_results(&mut state, results).await?     // 豆包：拼一条 user 轮
}
```

三个必须保留的护栏（现在 `run_turn` 已有，直接继承）：签名去重（同一 `name(args)` 重复 → 提示后重问）、`MAX_TOOL_CALLS`、`wrap_up`（超限后"不许调工具，直接总结"）。

三个必须新增的护栏：

1. **轮数上限更保守**（12 而不是 200）：每一轮都是一次真实的远端请求，有额度与风控成本。
2. **每轮间隔 ≥1.5 s**：同一个账号连续打请求最容易触发风控。
3. **取消要真取消**：豆包路径下 `cancel` 必须能中断在读的流（`select!` + `CancellationToken`），否则"停止"按钮又是摆设——这是上一轮梳理里已确认的 P0 缺陷，别在新区再犯一次。

### 5.5 数据外发：这一节必须写进产品

**本地工具一旦把文件内容回灌给豆包，就等于把本地文件发给了第三方。** 这与 NibChat 现在"密钥只存在本机、文件工具不出工作目录"的承诺是**冲突的**，必须显式设计：

| 措施 | 具体做法 |
|---|---|
| 知情同意 | 首次在豆包模式启用工具时弹一次确认："豆包是云端服务，工具读取的文件内容会发送到 www.doubao.com"，记入 `permissions.json` |
| 最小化外发 | `read_file` 在豆包模式下强制 `limit ≤ 200` 行；prompt 里也强调分段读（§5.2 第 6 条） |
| 目录黑名单 | `.env` / `*.pem` / `*.key` / `id_rsa*` / `*credentials*` 一律拒绝（在 `files.rs` 加一层，仅对 doubao provider 生效） |
| 结果脱敏 | 可选：把形如 `sk-…` / 长 hex / 邮箱 替换为 `[REDACTED]` 后再回灌 |
| 审计 | 每轮回灌写一条 `tool_audit` 日志（工具名 + 路径 + 字节数），设置页可查看"这次对话把哪些文件发了出去" |
| 关闭即恢复 | 切回 OpenAI provider 后一切照旧，不留后门 |

---

## 6. 云电脑（work）怎么用

**定位：一个工具，不是一种模式。** 因为它的能力和本地工具是互补的（云端有网、能跑代码、能出文档；本地才有文件），而不是替代。

```rust
// 给本地 agent 暴露成一个工具
doubao_cloud_task(prompt: String, model?: String, timeout_sec?: u64)
  → { text, files: [{name, url, local_path, size}], conversation_id, message_index, usage }
```

要点：

- **每次调用一个独立远端会话**（`set_session` 会清空上下文，跨任务复用会串味）。
- 超时分两层：首事件 30 s、总 600 s（研究实现是 300 s 硬超时，云电脑分钟级任务会被拦腰砍断）。
- 产物**一拿到就下载**（`url` 带 `x-signature`，会过期）；下载后立刻落盘到 `<workspace>/doubao/`，并返回本地路径。
- 修复 `file_block` 提取缺陷（§1.2 第一条），否则产物恒空。
- 取消 ≠ 云端停止：UI 必须说清"任务可能仍在云端运行并消耗额度"。
- 未知事件采样：把 `_ => {}` 改成"记录事件名 + 前 200 字节"（开关控制），跑一次真实任务就能把进度/步骤协议补齐——这是**唯一**能让我们看到"云端在干什么"的办法。

---

## 7. 许可证与合规（先解决，再动工）

研究项目 README 明确写了：**保留所有权利、非开源、仅授权个人学习、禁止再分发、禁止集成到商业产品、禁止打包分发**（`README.md` 第 341-367 行，`Cargo.toml` `license = "UNLICENSED"`）。

NibChat 是 MIT。**只要 NibChat 对外发布且内含这份代码，就是许可冲突。** 三个可选路径：

| 路径 | 做法 | 代价 | 我推荐吗 |
|---|---|---|---|
| **P1 私有 feature** | `Cargo.toml` 加 `[features] doubao = []`（默认关）；依赖走本地 `path`，`.gitignore` 排除；发布的 release 不含该 feature | 用户自己机器上用没问题；对外发布的二进制没有豆包 | ✅ **现阶段就选这个** |
| **P2 干净重写** | 只把"协议事实"（端点、字段、事件名）当规格，代码自己写；不复制任何源文件 | 工期 +1~2 周；协议事实本身仍需注意法律边界 | 发布前必须走 |
| **P3 取得书面许可** | 联系作者拿商业/再分发授权 | 需要沟通 | 若要做成产品，最干净 |

另外三条事实必须写进 README 与首次使用提示（不是免责套话，是真实技术事实）：

1. 它会**以用户自己的账号身份**发请求，用的是网页登录态 cookie（含 HttpOnly `sessionid`）。
2. 它会提交一份**非本机真实采集的设备指纹**（固定 WebGL/字体/`hardwareConcurrency:12`/`MacIntel` 屏幕串）。
3. 平台随时可能改协议导致整段失效，且失效表现为"空回复"；**可能触发账号风控**。额度按用户账号计。

---

## 8. 实施路线（每步都有验收标准）

| 阶段 | 内容 | 工期 | 验收标准 |
|---|---|---|---|
| **M0 协议探针** | 不动 NibChat。写 `examples/doubao_probe.rs`：读**现有**登录态 → 发一句 "只回复两个字：收到" → 打印所有 SSE 事件名与文本 | **2~4 小时**（登录态与指纹已兼容，见 §1.3） | 拿到完整回复 + `conversation_id`；事件名直方图存档 |
| **M1 旁路可用** | 方案 B：`doubao-mcp` 暴露 `ask` + `cloud_task`，挂进现有 MCP | 2~3 天 | 在 NibChat 里让模型调 `doubao__ask` 拿到回答；`cloud_task` 能下载回一个文件 |
| **M2 单轮 provider** | 方案 A 起步：provider 抽象 + 流式 + `chat://delta`；前端只加设置项 | 3~5 天 | 选豆包模式能流式聊；快速/专家可切；停止按钮真能停 |
| **M3 多轮与持久化** | `provider_sessions` 表 + 迁移 + 重启续聊 + 配额胶囊 | 2~3 天 | 重启应用继续问"上一条说的是什么"，答对 |
| **M4 工具协议闭环** | `ToolBlockFilter` + 清单注入 + 3 个工具（read/write/run）+ 审批 | 3~5 天 | "读一下 README 并总结"能自动完成，且审批弹窗正常 |
| **M5 鲁棒性** | repair、降级、轮数/间隔护栏、漂移检测、错误分层、外发确认 | 2~3 天 | 断网/空流/格式错 三种故障都有明确 UI 文案，不卡死 |
| **M6 云电脑与图片** | work 工具 + 产物落盘 + 图片生成（复用图片卡片） | 2~3 天 | 让 agent 生成一份文档并从云端取回；对话里让豆包画图能显示 |

累计约 **3~4 周**（含 M1 旁路）。M0+M1 就能回答"值不值得做下去"。

---

## 9. 可靠性运行手册

### 9.1 超时矩阵（现在全是缺省值，必须显式给）

| 层 | 值 | 理由 |
|---|---|---|
| 连接 | 10 s | 连接都建不上就别等了 |
| 首事件（SSE_ACK） | 30 s | 服务端可能排队；超过即判失败 |
| 空闲（两个事件之间） | 120 s | 研究文档实测"长文有 1~10 s 空档" |
| 单轮总时长 | 300 s（chat）/ 600 s（work） | work 是分钟级任务 |
| 工具执行 | 沿用 30 s（`run_command`） | 现状 |

### 9.2 重试矩阵（现状是"瞎重试"，会污染会话）

| 情形 | 能否重试 | 做法 |
|---|---|---|
| 请求未发出（连接失败） | ✅ | 指数退避 1s/2s/4s，最多 3 次 |
| 已发出但未收到 `SSE_ACK` | ✅ | 刷 msToken 后重发（**此时远端还没落消息**） |
| 收到 ACK 后断流 | ❌ **绝不自动重发** | 标记"回复不完整"，让用户手动"继续"（发一条"继续"是新消息，不污染） |
| HTTP 401/403 | ❌ | 提示重新登录豆包 |
| 空流 | ⚠️ 一次 | 刷 token 重试一次；再空 → 判"协议可能已变更"，提示切换 provider |
| 429 / 排队 | ✅ | 按 `Retry-After` 或 30 s 退避，最多 2 次 |

### 9.3 错误分层（现在全被压成"未收到有效 SSE 回复"）

```
未登录（identity 读不到 / code=-7 login required） → "登录豆包"
登录态过期（401/403/跳登录）                      → "登录已过期，重新登录"
签名失效（空流 / 连续 2 次空）                     → "豆包接口可能已变更，已切回 OpenAI 兼容模式"
风控/审核（图片空 / 特定 end_type）                → "请求被平台拒绝，换个说法"（不要重试，会加重风控）
额度不足（quota 接口 code≠0）                     → "账号额度不足"
网络/超时                                          → 具体数值 + 重试按钮
```

### 9.4 漂移检测（自己不知道什么时候坏，就等于永远不知道）

记录并上报（本地日志 + 设置页"诊断"面板）：

- 每种 SSE 事件的**出现次数直方图**；未知事件名占比 > 5% → 警告。
- `context_window_usage` 是否还下发。
- 每次请求的 `a_bogus` 长度（应为 196/200）、`msToken` 是否刷新过。
- 空流率、平均首字延迟、平均 tokens/s。
- 图片/文件 URL 的 403 率。

这些都是**几十行代码**的事，但决定了"协议变更时你是当天知道，还是三个月后才知道"。

---

## 10. 明确不做的（避免范围失控）

| 不做 | 原因 |
|---|---|
| ~~让豆包"看"图~~ | **已推翻**：五步上传链路已逆出并实现，见 [doubao-attachment-protocol.md](doubao-attachment-protocol.md) |
| ~~附件上传（PDF/Word 直接给豆包）~~ | **已推翻**，同上 |
| 多账号 | `paths::project_root()` 单 config，改造要动所有文件布局 |
| 同步远端会话列表/历史 | 相关接口未逆向（`/api/conversation/...` 属未知） |
| 让豆包输出脚本我们执行 | 审批粒度太粗、注入面太大。已有 `run_command` 工具，让模型显式调用即可 |
| 修改 NibChat 的历史编辑语义 | 豆包模式只追加；编辑会触发 reconversation，这是设计而不是缺陷 |

---

## 11. 必须先抓包确认的 5 件事（M0 的全部产出）

> 原第 1 项"登录态字段是否对得上"已在 §1.3 现场核对完成：**完全兼容**，不再是风险。

1. **SSE 错误事件长什么样**：✅ **已解决** — 是 `STREAM_ERROR`，`extra.decision` 是二次编码的
   JSON 字符串，`type:verify` 才是真判定（码面 `error_code:710022004` "rate limited" 是另一回事）。
   见 `risk.rs`。
2. **`end_type` 除 1 之外的值**：语义是"审核拦截"还是"超时"？决定文案。
3. **豆包会不会在文本里回 `tool_calls`**：抓一次它自主调工具（搜索/绘图）的流，确认是否真的没有任何结构化工具事件。
4. **云电脑的进度事件**：跑一次真实工作任务，把 `SSE_DEBUG` 打开，收集所有未知事件名。
5. **上传接口到底存不存在**：✅ **已解决 — 存在**，是 ImageX 五步链路（prepare_upload →
   ApplyImageUpload → TOS PUT → CommitImageUpload → pre_handle），已实现并真机跑通。
   见 [doubao-attachment-protocol.md](doubao-attachment-protocol.md)。

---

## 12. 与"官方 API / 现有本地网关"的取舍

现场 `models.json` 指向 `http://127.0.0.1:8788/v1`（本地网关 + `hy4flash-free`），说明你现在已经有一条可用的 OpenAI 兼容通道。那么豆包网页版到底多给什么：

| 能力 | 现有 OpenAI 兼容通道 | 豆包网页版 |
|---|---|---|
| 标准工具调用 | ✅ 原生 `tools` | ❌ 只能文本协议（脆弱、耗 token） |
| 流式 | ✅ | ✅（事件更杂） |
| 图片生成 | ⚠️ 看网关 | ✅ 直接出图（`2074` 块） |
| 云电脑 / 云端 agent | ❌ | ✅ **这是独有能力** |
| 第三方模型（DeepSeek V4 / GLM 5.4 / Qwen 4 / Kimi K3 / MiMo） | 需自己有 key | ✅ 走云电脑通道（免 key，用账号额度） |
| 稳定性 | 取决于网关 | ❌ 协议随时变、有风控、无错误码 |
| 成本 | 看网关 | "免 key"，但消耗账号额度且不可控 |
| 合规 | ✅ | ❌ ToS 风险 + 研究项目许可限制 |

**结论**：**值得做的不是"用豆包替代现有通道"，而是"用豆包补两块短板"**——云电脑（云端 agent）和免 key 的第三方模型。纯对话用现有通道更稳；"本地智能体"用现有通道的原生 `tool_calls` 更可靠。所以建议**默认仍走 OpenAI 兼容通道，豆包作为可选 provider + 一个云电脑工具**，而不是把豆包做成唯一后端。

---

## 13. 今天就能做的三件事

1. **M0 探针**（2~4 小时）：`examples/doubao_probe.rs` 读 `%USERPROFILE%\NibChat\doubao_identity.json`（结构已核对兼容），发一句短问，打印事件直方图。跑通 = 方案成立；空流 = 先查签名常量与 UA 一致性。
2. **修 3 个前置缺陷**（半天，都在 NibChat 侧）：`protocol` 字段进 `ModelConfig`（现在会被静默丢弃）、`provider_sessions` 建表 + `user_version` 迁移、`cancel` 做成真取消（上一轮已确认的 P0，别带进新区）。
3. **把许可证问题定下来**（1 小时）：选 P1（`feature = "doubao"` 默认关 + path 依赖 + `.gitignore`），并在 README 加一段"豆包功能不随发布版分发"的说明。这件事拖到后面会变成返工。

---

## 附录 A：配置形状草案

```jsonc
// models.json（向后兼容：老文件没有 protocol 就默认 openai）
{
  "protocol": "doubao",            // 'openai' | 'doubao'
  "provider": "custom",
  "baseUrl": "",                   // doubao 模式下忽略
  "model": "",
  "apiKey": "",                    // doubao 模式下忽略
  "reasoningEffort": "off",        // openai 用
  "doubao": {
    "form": "chat",                // 'chat' | 'work'
    "mode": "fast",                // 'fast' | 'expert'   仅 form=chat
    "modelKey": "0",               // chat: 0/3   work: 9 或 person-*
    "allowLocalTools": false,      // 是否允许把本地文件内容发到豆包
    "maxToolRounds": 12,
    "minRequestIntervalMs": 1500
  }
}
```

## 附录 B：新增命令与事件

| 类型 | 名称 | 说明 |
|---|---|---|
| command | `doubao_probe` | 发一条测试消息，返回事件直方图（诊断用） |
| command | `doubao_quota` | 账号额度 + 最近上下文用量 |
| command | `doubao_set_session` | `{form, mode, modelKey}`，切换即重建远端会话 |
| command | `doubao_reset_remote` | 强制重建远端会话（用本地历史播种） |
| event | `chat://tool-intent` | 文本协议解析出意图但尚未执行（前端显示"准备调用…"） |
| event | `doubao://quota` | 每轮结束后推送用量 |

## 附录 C：关键文件落点

```
src-tauri/src/agent/providers/
├── mod.rs                 ← 改：Provider trait（stream / apply_tool_results）
├── openai.rs              ← 拆出：现有 stream_chat
└── doubao/
    ├── mod.rs             ← ProviderName::Doubao
    ├── identity.rs        ← 读登录态（复用 NibChat 现有 doubao_identity.json）
    ├── sign.rs            ← a_bogus / msToken（按协议事实重写）
    ├── body.rs            ← client_meta / option / ext（chat + work 两套）
    ├── sse.rs             ← 5 个事件 + 未知事件采样
    ├── filter.rs          ← ToolBlockFilter（文本协议状态机）
    └── media.rs           ← 10020 文件 / 2074 图片 提取 + 即时落盘
src-tauri/src/agent/chat.rs      ← 改：run_turn 分叉成 execute_calls()
src-tauri/src/agent/projection.rs← 改：build_request 按 provider 分叉
src-tauri/src/app/storage.rs     ← 改：provider_sessions + 迁移
src-tauri/src/agent/models.rs    ← 改：protocol + doubao 段
src/settings/model-settings.js   ← 改：协议选择
src/chat/composer.js             ← 改：快速/专家、云电脑模型下拉
```
