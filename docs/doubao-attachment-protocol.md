# 豆包附件上传协议（已实机验证）

> 状态：**已实现并真机跑通**（2026-11-30 21:31 抓包，同日 21:52 端到端验证通过）。
>
> 本文取代以下旧结论：
> - `doubao-web-agent-design.md` §10「上传 不存在」、C4「没有上传链路」、§420–421
> - `doubao-chat-agent-plan.md` §47「附件传不过去」、§410–411、§3
>
> 实现在 `src-tauri/src/agent/doubao/upload.rs`（链路）+ `body.rs`（`attachment_block`）
> + `turn.rs`（读附件/上传/首轮发送）。

---

## 0. 一句话

附件走 **ImageX（字节的对象存储网关）五步链路**，落地成一个 `attachments[].uri`，
再以**独立的一条 `block_type:10052` 消息**随 completion 发出去。服务端只认 uri +
identifier，没有别的信息入口。

---

## 1. 五步链路

| # | 请求 | 鉴权 | 作用 |
|---|---|---|---|
| 1 | `POST /alice/resource/prepare_upload` | 21 参数 query + `msToken` + `a_bogus` + Cookie | 换 STS 临时凭证（1 小时） |
| 2 | `GET /top/v1?Action=ApplyImageUpload` | **AWS SigV4**（用第 1 步的 STS，不带 Cookie） | 申请 `StoreUri` / `Auth` / `UploadID` |
| 3 | `POST https://<UploadHost>/upload/v1/<StoreUri>` | `authorization: <第 2 步的 Auth>` | 直传字节到 TOS |
| 4 | `POST /top/v1?Action=CommitImageUpload` | **AWS SigV4** | 提交，拿确认 Uri（图片还回宽高/格式） |
| 5 | `POST /alice/message/pre_handle_v2_without_conv` | 21 参数 query + `a_bogus` + Cookie | 登记 uri + identifier，回 `pre_generate_id` |

### 1.1 分组规则（容易写错）

- `prepare_upload` **按 `resource_type` 分组，每种类型只调一次**。
  2 个文档 = 1 次 prepare + 2×(Apply/PUT/Commit/pre_handle)。
- 其余四步**每个文件各一次**。

### 1.2 第 1 步：prepare_upload

```
POST /alice/resource/prepare_upload?<21 参数>&msToken=…&a_bogus=…
Content-Type: application/json
Cookie: …

{"tenant_id":"5","scene_id":"5","resource_type":1|2}
```

响应：

```jsonc
{"code":0,"data":{
  "service_id": "a9rns2rl98",          // 图片
  "upload_path_prefix": "rc/pc/bot-chat",
  "upload_host": "imagex.bytedanceapi.com",
  "upload_auth_token": {"access_key":"…","secret_key":"…","session_token":"…"},
  "expired_time": "…+08:00"
}}
```

**`resource_type` 决定一切**：

| | `resource_type` | `service_id` |
|---|---|---|
| 文档 | 1 | `ik7evvg4ik` |
| 图片 | 2 | `a9rns2rl98` |

> 早期笔记里写的「图片走 a9rns2rl98、文档走 ik7evvg4ik，但 prepare_upload 只返回一个」
> 是因为当时只传了一种类型。实际是按类型各调一次。

### 1.3 第 2/4 步：AWS SigV4

凭证来自第 1 步的 `upload_auth_token`：

- `AccessKeyId` = `access_key`
- `SecretAccessKey` = `secret_key`
- `SessionToken` = `session_token`
- Region = `cn-north-1`，Service = `imagex`

**这两个请求不带 Cookie**，鉴权纯靠 SigV4。

两个请求的 `SignedHeaders` 不同：

```
ApplyImageUpload (GET)   : x-amz-date;x-amz-security-token
CommitImageUpload (POST) : x-amz-content-sha256;x-amz-date;x-amz-security-token
```

#### 踩过的坑（会直接 403）

GET 的 payload hash **必须用空字符串的 sha256**
（`e3b0c442…b855`），**不能用 `UNSIGNED-PAYLOAD`**。

原因：`UNSIGNED-PAYLOAD` 要求请求里显式声明（`X-Amz-Content-Sha256`
query param 或同名 header），而真实流量两者都没有。用 `UNSIGNED-PAYLOAD`
会得到 `{"ResponseMetadata":{"Error":{"CodeN":100010,"Code":"SignatureDoesNotMatch"}}}`。

`ApplyImageUpload` 的 query：

```
Action=ApplyImageUpload&Version=2018-08-01&ServiceId=<service_id>
&NeedFallback=true&FileSize=<n>&FileExtension=.png&s=<10 位随机>
```

`CommitImageUpload` 的 query 只有三个字段，body 是 `{"SessionKey":"<上一步的>"}`。

### 1.4 第 3 步：TOS 直传

```
POST https://<UploadHost>/upload/v1/<StoreUri>
authorization: <第 2 步的 Auth，形如 SpaceKey/<service_id>/<N>/:version:v2:<JWT>>
content-crc32: <文件 CRC32，小写 hex，无前缀>
x-storage-u: <identity 的 doubao_uid>
content-type: application/octet-stream
content-disposition: attachment; filename="undefined"
referer: https://www.doubao.com/
```

三个必须照抄的点：

1. `content-crc32` 要自己算（抓包：68 字节 PNG → `710a3333`）。
2. `x-storage-u` **就是** `identity.user.doubao_uid`（抓包值 `992208695068747` 与本地 identity 一致），不用新增字段。
3. `content-disposition` 里网页端真的发 `filename="undefined"`（它自己没传文件名）。照抄，别"修正"。

### 1.5 第 5 步：pre_handle

```
POST /alice/message/pre_handle_v2_without_conv?<21 参数>&msToken=…&a_bogus=…
```

文档（`entity_type:1` / `file.file_type:1`）：

```jsonc
{"uplink_entity":{
   "entity_type":1,
   "entity_content":{"file":{
     "file_name":"notes.txt","key":"tos-cn-i-ik7evvg4ik/<hash>.txt",
     "md5":"<文件 MD5>","file_type":1,
     "image":{"key":"<同一个 uri>"},"size":28}},
   "identifier":"<uuid>"},
 "bot_id":"7338286299411103781","local_message_id":"<uuid>"}
```

图片（`entity_type:2` / `file.file_type:2`，且 `entity_content` 多一层顶层 `image`）：

```jsonc
{"uplink_entity":{
   "entity_type":2,
   "entity_content":{
     "file":{"file_name":"shot.png","key":"tos-cn-i-a9rns2rl98/<hash>.png",
             "md5":"…","file_type":2,
             "image":{"key":"<同一个 uri>"},"size":68},
     "image":{"key":"<同一个 uri>"}},
   "identifier":"<uuid>"},
 "bot_id":"…","local_message_id":"…"[, "pre_generate_id":"…"]}
```

响应：`{"code":0,"data":{"pre_generate_id":"63455901162382850"}}`。

**`pre_generate_id` 是回传的**：同一条消息的第一个附件不带它，响应给出，
后续附件带回去。它**不出现在 completion 请求体里**（那里只认 identifier + uri）。

---

## 2. completion 请求体：多一条消息

有附件时 `messages` 是**两条**：附件消息在前、文本消息在后。

```jsonc
"messages": [
  {
    "local_message_id": "<**必须**等于 pre_handle 用过的那个>",
    "content_block": [{
      "block_type": 10052,
      "content": {
        "attachment_block": {
          "attachments": [
            // 图片
            {
              "type": 1,
              "identifier": "<uuid，与 pre_handle 同一个>",
              "image": {
                "name": "shot.png",
                "uri": "tos-cn-i-a9rns2rl98/<hash>.png",
                "image_ori": {"url": "", "width": 1, "height": 1,
                              "format": "png", "url_formats": {}}
              },
              "parse_state": 0, "review_state": 1,
              "upload_status": 1, "progress": 100, "src": ""
            },
            // 文档
            {
              "type": 3,
              "identifier": "<uuid>",
              "file": {
                "uri": "tos-cn-i-ik7evvg4ik/<hash>.txt",
                "url": "", "file_type": 0,
                "name": "notes.txt", "size": 28
              },
              "parse_state": 1, "review_state": 1,
              "upload_status": 1, "progress": 100, "src": ""
            }
          ]
        },
        "pc_event_block": ""
      },
      "block_id": "<uuid>", "parent_id": "",
      "meta_info": [], "extra_info": {}, "append_fields": []
    }],
    "message_status": 0
  },
  { "local_message_id": "<不同的 uuid>", "content_block": [{ "block_type": 10000, … }], "message_status": 0 }
]
```

### 2.1 三套编号，互不推导

| 场合 | 文档 | 图片 |
|---|---|---|
| `prepare_upload` 的 `resource_type` | 1 | 2 |
| `pre_handle` 的 `entity_type` / `file.file_type` | 1 | 2 |
| `attachment_block` 的 `type` | **3** | **1** |
| `attachment_block.file.file_type` | **0** | —（图片没有 file） |

`parse_state`：文档 `1`、图片 `0`（照抓包）。

### 2.2 其它两处变化

- `option.collect_id` 与 `ext.collection_id` 是**真 uuid，且两处同值**（此前实现发的是空串）。
- `attachment_block.image.image_ori` 的宽高/格式来自第 4 步 `PluginResult` 的
  `ImageWidth` / `ImageHeight` / `ImageFormat`。

---

## 3. 验证方法

单测锚住加密原语与形状（`upload.rs` / `body.rs` 的 `#[cfg(test)]`）：

- CRC32 / MD5 / SHA256 / HMAC-SHA256（RFC 4231 向量）/ UTC 日期换算
- SigV4 的 `SignedHeaders` 在 GET 与 POST 下不同
- `attachment_block` 图片/文档两套字段、`parse_state` 差异、顺序保持
- `collect_id == collection_id` 且非空

真机（`cargo test --bin nibchat <name> -- --ignored --nocapture`）：

| 测试 | 验证的东西 |
|---|---|
| `doubao_live_upload_png` | 五步链路 + 图片宽高 |
| `doubao_live_upload_documents` | 分组规则（2 文档 1 次 prepare） |
| `doubao_live_attachment_round` | 端到端：模型读出文件里的哨兵串 `NIBCHAT-PROBE-7731` |

---

## 3.5 踩过的坑：TLS 后端导致 CRC 不匹配（必读）

这是实现期最难定位的一个 bug，记下来免得重踩。

**现象**：小文件（约 50KB）上传成功，**大文件（≥512KB）必挂**，且失败得很误导：

```
TOS PUT → HTTP 200
body: {"code":4007,"apiversion":"v1","message":"Mismatch CRC32",
       "data":{"client_hash":"9cebe912","server_hash":"a2725254"}}
→ 对象没落盘 → CommitImageUpload 返回 UriStatus=2001（"文件不存在"）
```

用户看到的是 `CommitImageUpload 拒收对象：UriStatus=2001`，跟 CRC 毫无关联。

**排查过程**（每一步都是排除法）：

| 检查 | 结果 |
|---|---|
| DNS / TCP 443 到三个 TOS host | 正常 |
| TLS 握手（curl + node） | 正常 |
| crc32 算法 | 正确：Node 独立实现算出的值与 Rust 完全一致 |
| 同一份字节 + 同一个 CRC 用 `curl` 发 | **成功**（服务端确认 `crc32` 一致） |
| reqwest 纯 HTTP 本地回环发 2,000,000 字节 | **完全正确**（`Content-Length` 与 body 一致） |
| curl 强制 `--http1.1` | **成功**（所以不是 HTTP 版本） |
| 关掉 ALPN（`native-tls-no-alpn`） | 无效，CRC 值一模一样 |
| 换成 rustls + ring | **全部通过**（0.05 / 0.5 / 1 / 2 MB） |

**结论**：`reqwest 0.13.5 + native-tls` 在 Windows 上发 HTTPS 大 body 时会把数据搞坏
（body 组装正确，坏在 TLS 写路径）。`curl` 用的同样是 SChannel 却没事，说明不是 SChannel
本身，而是 native-tls 那层封装。

**修法**（已落地在 `Cargo.toml`）：

```toml
reqwest = { version = "0.13", default-features = false,
            features = ["json","stream","rustls-no-provider","charset"] }
rustls = { version = "0.23", default-features = false,
           features = ["ring","std","tls12","logging"] }
```

用 `rustls-no-provider` 而不是 `rustls`：后者会拉 `aws-lc-rs`/`aws-lc-sys`，在 MSVC 上
编译很重且曾经触发过 `D8050` / `LNK1104`。`ring` 能过。

因为选了 `no-provider`，**建 TLS 连接前必须自己装 provider**（否则第一个 HTTPS 请求 panic）：

```rust
rustls::crypto::ring::default_provider().install_default().ok();
```

代码里放在 `util::install_crypto_provider()`，用 `Once` 保证只装一次，
`Chat::open` 与上传客户端创建前都会调用。

**防回归测试**：

- `reqwest_sends_the_body_verbatim`（纯本地、不联网）：本地起 socket，逐字节核对 reqwest
  发出去的 body。
- `doubao_live_upload_pdf_sizes`（真机）：0.05 / 0.5 / 1 / 2 MB 四档都要成功。

---

## 3.6 豆包生成 / 编辑出来的图片（`creation_block`）

发 `attachment_block` 是「我们给豆包看文件」；豆包**返回**图片走的是另一套 block。

真机（2026-11-30 23:59，让它把绿底图改成红底）抓到的形状：

```jsonc
{"block_type": 2074,
 "content": {"creation_block": {"creations": [{
   "type": 1, "id": "40640750751124482",
   "gen_detail": {"task_type": 2,
                  "ref_images": [{"url": "…原图签名URL…", "width": 480, "height": 360}]},
   "can_publish": true,
   "image": {"key": "tos-cn-i-a9rns2rl98/rc_gen_image/<hash>.jpeg",
             "image_thumb": {"url": "https://p11-flow-imagex-sign.byteimg.com/…",
                             "width": 1792, "height": 1344,
                             "url_formats": {"heic": "…"}}}}
 ]}}}
```

同时 `ext` 里会带工具元信息：

```jsonc
"ai_creation_tool_list": "[{\"task_id\":40640750751124482,
                            \"tool_name\":\"image_edit\",
                            \"req_key\":\"seedream_v50s_flow\",
                            \"status\":4,\"fail_code\":0}]"
```

### 四个必须知道的点

1. **两段式**：先生成一个只有 `placeholder` 的 block（有宽高 + 模型名文案，**没有 `key`**），
   几十秒后才补上真实 `image.key` + `image_thumb.url`。「没有 key」＝还在生成，不是失败。
2. **`image.key` 是永久的**（TOS 对象键），`image_thumb.url` 是带签名的临时地址。
   快速显示用 url，长期可用性看 key。
3. **`SSE_REPLY_END.brief` 是 `"[卡片]"`**——所以别指望从文本兜底里找到图。
4. 走的是 **`Agent-Creation`** 分支（`llm_intention: multi_agent`、`use_creation: 1`、
   `attachment_scene: 4`），不是普通的 `vlm`。

### NibChat 的实现

| 位置 | 做法 |
|---|---|
| `sse.rs` | `CreationImage` + `creation_images()`，只认已经有 `image.key` 的（placeholder 跳过） |
| `client.rs` | `Acc.images` 按 key 去重；`send_streaming` 新增 `on_image` 回调，每批 chunk 只推新增的 |
| `turn.rs` | 下载到 `uploads/` → 发 `chat://image`（带 base64 与相对路径）。界面只用本地渲染 |
| `chat.js` | `rememberImage` 按 key 索引，重复事件原地更新，不再插第二张 |
| `media.js` | 只认 `part.data`；下载失败或数据为空 → 占位符。刻意不暴露 CDN 签名地址 |

**为什么只能拿到缩略图（已知限制）**

`creation_block` 只下发 `image_thumb.url`，模板是 `~tplv-a9rns2rl98-cthumb_lwm3.png`，
实测下载得到 288×384 / 384×288。而 `image_thumb.width/height` 写的是**原图尺寸**
（如 1344×1792）——两者不一致，直接采信会误导。

网页端另有一个 `~tplv-a9rns2rl98-cgen_wm0.png` 的地址（实测 1792×1344），但
**不在任何我们能拿到的接口里**：

| 来源 | 含 `cgen_wm0` |
|---|---|
| 实时 SSE 的 `creation_block` | 否 |
| `/im/chain/single`（历史消息） | 否 |
| `/im/conversation/batch_get`（会话批量） | 否 |
| 前端 JS bundle 的模板名字面量 | 否 |
| 点开图片时的新请求 | 无（URL 早已在页面数据里） |

签名严格绑定模板：把 `cgen_wm0` 的 URL 换成 `cthumb_lwm3`、或删掉 `~tplv-` 后缀，
都返回 **403**。所以从现有接口推导不出原图地址。

**当前做法**：照旧下载缩略图，但 `CreationImage.width/height` 记**实际下载到的**
像素（`util::image_size` 解文件头，不采信服务端声明值），前端据此标注
「预览图 W×H（原图 W×H）」，避免用户拿去打印。

**如果以后要原图**：需要抓「首次进入会话」的初始化响应，或找到 ImageX 的下载签名接口。

---

## 4. 已知边界

- **文件夹不能上传**：协议只收单个文件。`folder` part 会跳过，并在 prompt 里如实说明。
- **每轮重新上传**：`uri` 能否跨轮复用未验证。实现按"每轮走完整五步"处理（保守）。
- **审核是服务端的**：`review_state` / `parse_state` 由服务端回填，客户端照抄。附件是独立
  审核对象，所以审核成本高于纯文本；实测单次突发不必然触发风控，但长期高频未验证。
- **`pre_generate_id` 的用途未验证**：它不进 completion，可能只服务网页端的文档预览。
  实现选择如实回传（与网页端一致）。
- **STS 有效期 1 小时**：`expired_time` 由服务端给；当前实现每次上传都重新取，
  所以不需要缓存或刷新逻辑。
