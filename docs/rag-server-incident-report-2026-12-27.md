# NibChat 官方知识库（RAG）连不上 / 工具调用异常 排查报告

日期：2026-12-27
排查人：NibChat 客户端侧
服务端项目：`C:\Users\34619\Desktop\Programs\NibChat-Server`（`docs/API.md` 对应的 Go 后端）

---

## 一、结论（TL;DR）

排查时（2026-12-27 18:20–18:28 本地时间 / 10:20–10:28 UTC）观察到：

1. **业务后端本身疑似已停止运行**：EasyTier 内网 `10.126.126.4:8080` 的 TCP 8080 端口**不通**（22/3389 通，8080 超时）；因此 `https://4b2deaa8ace5.eicp.fun` 的所有请求都被花生壳边缘网关以 **HTTP 500** 挡掉，返回的是网关自己的 HTML 错误页（`X-Hsk-Edge-Error: UNKNOWN`，「服务暂时不可用 / 请求未能成功转发到目标服务，请稍后重试。」），不是后端返回的 JSON。
2. **推理服务 modelsvc 正常**：`10.126.126.3:8010/health` 直连返回 `200 {"status":"ok","embed_model":"bge-small-zh-v1.5-int8","rerank_model":"bge-reranker-base-int8"}`。
3. **历史任务失败原因已明确**：在故障发生前抓到的 `/api/rag/jobs` 记录显示，最近 3 个 `create` 任务（#28 #29 #30）状态 `failed`、`stage=failed`、`embedded_chunks=0/1`、`error="embedding service unavailable"`，而更早的 #21–#27 全部 `done`。说明**在 2026-12-25 19:22–19:38 UTC 那段时间**，后端 worker 调 `/embed`（modelsvc）失败；之后恢复（#27 之前和搜索都正常）。现在 modelsvc 已健康，这条报错应是历史遗留（若再次创建文档仍失败，需要看 worker 日志确认）。

---

## 二、客户端两个工具对应关系（供后端对表）

客户端代码：`src-tauri/src/feature/cloud.rs`，`request()` 用 `{server}{path}` + `Authorization: Bearer <token>`，`server` 取自本机 `account.json`（默认 `https://4b2deaa8ace5.eicp.fun`）。

| 客户端工具（MCP 工具名） | 请求方法 & 路径 | 说明 |
|---|---|---|
| `rag_list_jobs` | `GET /api/rag/jobs?limit=20` | 列出最近异步任务，`limit` 默认 20，范围 1–100 |
| `rag_preview_chunks` | `POST /api/rag/preview-chunks` | body `{content, size?, overlap?}` |
| `rag_list_documents` | `GET /api/rag/documents` | |
| `rag_get_document` | `GET /api/rag/documents/{id}` | |
| `rag_get_document_chunks` | `GET /api/rag/documents/{id}/chunks` | |
| `rag_create_document` | `POST /api/rag/documents` | 异步，返回 202 + job |
| `rag_update_document` | `PUT /api/rag/documents/{id}` | 异步，返回 202 + job |
| `rag_delete_document` | `DELETE /api/rag/documents/{id}` | |
| `rag_stats` | `GET /api/rag/stats` | |
| `rag_storage` | `GET /api/rag/storage` | |
| `rag_search` | `POST /api/rag/search` | |
| `rag_get_job` | `GET /api/rag/jobs/{id}` | |

客户端所有请求：连接超时 8s，请求超时 30s（`feature/cloud.rs` 的 `CONNECT_TIMEOUT_SECS = 8` / `REQUEST_TIMEOUT_SECS = 30`）。客户端 `translate_error()` 把 `embedding service unavailable` 翻成「知识库检索服务暂不可用」，把超时翻成「连接服务器超时，请检查网络后重试」。

---

## 三、实测记录

### 3.1 故障前（2026-12-27 18:20–18:21 / 10:20–10:21 UTC 左右）——仍正常

```
GET  https://4b2deaa8ace5.eicp.fun/health             -> 200，0.39–9.2s（首次偶发慢）
POST /api/rag/preview-chunks  x3                      -> 200，0.61–0.75s，返回 chunks
GET  /api/rag/jobs?limit=10                           -> 200，0.74s
POST /api/rag/search {"query":"test","top_k":2}       -> 200，2.9s，返回 2 条结果
GET  /api/rag/stats                                   -> 200，1.1s
GET  /api/rag/storage                                 -> 200，0.95s
GET  /api/rag/documents                               -> 200，0.85s
GET  /api/rag/jobs/31 （刚创建的探针任务）              -> 正常返回时（见 3.2）
```

抓到 `/api/rag/jobs` 返回数据（节选）：

```
30 create failed stage=failed emb=0/1 err=embedding service unavailable kb-upload-test
29 create failed stage=failed emb=0/1 err=embedding service unavailable 界面测试文档-待删除
28 create failed stage=failed emb=0/1 err=embedding service unavailable probe-test-delete-me
27 create done   ... conc-8
26 create done   ... conc-2
...
```

> 说明：这三个 `failed` 任务是在 2026-12-25 19:22–19:38 UTC 创建的探针/测试文档，失败于 `embedding service unavailable`。`rag_list_jobs` 只是真实展示它们的状态；使用上表现为「最近 3 个 create 任务全部 failed」。

### 3.2 故障出现（2026-12-27 18:21–18:22 本地时间 / 10:21–10:22 UTC）

- 18:21:17 创建探针文档 `POST /api/rag/documents {"title":"report-probe-2","content":"测试内容。第二句。"}` → **202**，返回 `job id=31`（`status=pending, stage=queued, total_chunks=1`）。此时服务端还正常。
- 约 20 秒后（18:21:40 前后）再查 `GET /api/rag/jobs/31`，开始返回 **HTTP 500 HTML**（花生壳边缘网关错误页，非后端 JSON）：
  ```
  HTTP/1.1 500 Internal Server Error
  Cache-Control: no-store
  Content-Type: text/html; charset=utf-8
  X-Hsk-Edge-Error: UNKNOWN
  <title>服务暂时不可用</title>
  <h1>服务暂时不可用</h1>
  <p>请求未能成功转发到目标服务，请稍后重试。</p>
  ```

### 3.3 直接验证后端与推理服务（18:22–18:28 本地时间）

| 探针 | 结果 |
|---|---|
| `curl https://4b2deaa8ace5.eicp.fun/health`（连续 ~10 次，18:22–18:26） | 全部 **500**，均为此网关 HTML 错误页（804 字节），耗时 0.28–0.40s |
| `curl https://4b2deaa8ace5.eicp.fun/`、`/robots.txt` | 同样 500 网关页（说明是整站代理失败，不是单个路由） |
| `curl --noproxy '*' http://10.126.126.4:8080/health`（EasyTier 直连） | TCP 000（连接超时/被拒，2–6s） |
| `bash /dev/tcp/10.126.126.4/8080` | 不通（**8080 端口关闭或服务未监听**） |
| `bash /dev/tcp/10.126.126.4/22`、`/3389` | **通**（win-corePc 主机在线、EasyTier 链路通） |
| `ping 10.126.126.4` | 通，25%–50% 丢包，往返 41–82ms（EasyTier 链路本身有丢包） |
| `curl --noproxy '*' http://10.126.126.3:8010/health`（modelsvc） | **200** `{"embed_model":"bge-small-zh-v1.5-int8","rerank_model":"bge-reranker-base-int8","status":"ok"}`，0.15s |
| `curl --noproxy '*' http://10.126.126.4:8080/api/rag/jobs?limit=2` | 000（超时） |

**判断**：win-corePc（10.126.126.4）机器在线、EasyTier 能 ping 通、modelsvc 正常，但 **TCP 8080 不通** → `nibchat-server.exe` 进程挂了 / 计划任务 `NibChatServer` 没在跑 / 端口没监听 / 防火墙拦截之一；花生壳边缘映射（`4b2deaa8ace5.eicp.fun` → win-corePc:8080）因此返回统一的 500「服务暂时不可用」。

---

## 四、客户端表现解释

- 用户截图里 `rag_list_jobs` 输出「最近 3 个 create 任务全部 failed：embedding service unavailable」：这是 3.1 抓到的**真实任务记录**（历史 12-25 的任务失败），非本次故障造成；客户端把 `error` 原文带出来，模型转述成中文。
- `rag_preview_chunks` 显示「超时，连接服务器超」：对应本次故障期间网关 500/直连超时，或客户端 30s 请求超时（`连接服务器超时，请检查网络后重试`）。当前后端 8080 未监听，所有 `/api/rag/*` 都会失败，不只是 preview。
- 客户端在收到 HTTP 500 且 body 非 JSON（HTML 错误页）时，`translate_error()` 会落入 `服务器返回错误（HTTP 500）`；但若连接直接超时则显示「连接服务器超时」。本次两种都出现了。

---

## 五、给后端的排查建议

1. **先恢复 `win-corePc` 上的 `nibchat-server.exe`**：检查计划任务 `NibChatServer`（SYSTEM、开机启动）是否运行，`C:\nibchat\logs\nibchat-server.log` 最后几行、`run-nibchat.cmd`、`C:\nibchat\nibchat-server.env`，以及 `netstat -ano | findstr :8080`；顺带看 Windows 防火墙是否放行 8080（EasyTier 接口）。
2. 重启后从 EasyTier 直连验证：`curl http://10.126.126.4:8080/health`，再验证 `https://4b2deaa8ace5.eicp.fun/health`。
3. **查 12-25 那 3 个 `embedding service unavailable` 失败**：如果是 modelsvc 在那段时间重启/超时，确认 worker 调 `MODEL_SVC_URL`（`http://10.126.126.3:8010`）的超时设置；现在 modelsvc 双侧都健康（0.15s），可重试创建文档验证。
4. **花生壳映射的现象**：后端未监听时，网关对所有路径返回 HTTP 500 + 804 字节 HTML（`X-Hsk-Edge-Error: UNKNOWN`），而不是 502/503 JSON。建议客户端/监控识别这种非 JSON 的 500（当前客户端会显示「服务器返回错误（HTTP 500）」）；服务端若可从花生壳侧看映射健康状态，也可加个探活。
5. **链路质量**：EasyTier `10.126.126.4` ping 丢包 25–50%、延迟 41–82ms，偶发 `/health` 响应 9.2s（首次），说明 EasyTier 链路抖动较大；客户端超时是连接 8s / 请求 30s，若后续仍有偶发超时，可考虑在客户端增大超时或提示重试。

---

## 六、附：本次排查涉及的客户端代码位置

- 服务器地址：`src-tauri/src/feature/account.rs` → `DEFAULT_SERVER = "https://4b2deaa8ace5.eicp.fun"`（旧地址 `http://104.208.88.161:8080` 为 `LEGACY_SERVER`，读到旧地址时自动迁移）
- RAG HTTP 封装：`src-tauri/src/feature/cloud.rs`（`client()`、`request()`、`translate_error()`、`wait_job()`）
- 工具注册：`src-tauri/src/feature/cloud.rs` → `tools()` / `call()`；内置工具表 `src-tauri/src/tools/mcp/mod.rs` → `builtin_tools()` / `call_builtin_with()`
- 任务进度字段（`total_chunks` / `embedded_chunks` / `stage`）已在客户端 `RagJob` 解码，`knowledge-view.js` 显示为「阶段 已处理/总数」
