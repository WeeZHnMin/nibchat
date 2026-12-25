import { icon } from "../app/icons";

const shortcutRows = [
  ["toggle", "显示 / 隐藏窗口", "弹出对话聊天界面；已在前台时收起到托盘", "未设置"],
  ["newChat", "新建对话", "仅在 NibChat 窗口聚焦时生效", "未设置"],
  ["history", "查看历史会话", "仅在 NibChat 窗口聚焦时生效", "未设置"],
  ["translate", "打开翻译", "弹出窗口并切到翻译界面", "未设置"],
  ["screenshot", "截图翻译", "截屏后直接送进翻译页（仅 Windows）", "未设置"],
]
  .map(
    ([action, title, hint, accelerator]) => `
      <div class="setting-row" data-action="${action}">
        <div class="setting-copy">
          <strong>${title}</strong>
          <span>${hint}</span>
        </div>
        <button class="shortcut-key" id="${action}-shortcut" data-action="${action}" type="button">${accelerator}</button>
      </div>`,
  )
  .join("");

const presets = [
  ["filesystem", "文件读写（官方）", "需要 Node，在设置里选目录"],
  ["fetch", "网页抓取（官方）", "需要 uv，读取 URL 内容"],
  ["memory", "记忆存储（官方）", "需要 Node，跨对话记住信息"],
  ["custom", "自定义 / 我自己写", "看到下面的说明"],
]
  .map(
    ([key, title, hint]) => `
      <button class="mcp-preset" type="button" data-preset="${key}">
        <strong>${title}</strong>
        <span>${hint}</span>
      </button>`,
  )
  .join("");

export function settingsViewHtml() {
  return `
    <section class="settings-view" id="settings-view" aria-label="设置" tabindex="-1" hidden>
      <div class="settings-page">
      <header class="settings-header">
        <button class="icon-button" id="settings-back" type="button" aria-label="返回聊天" title="返回聊天">${icon("back")}</button>
        <h1>设置</h1>
      </header>

      <section class="settings-section" id="account-section">
        <div class="settings-section-head">
          <h2>NibChat 官方账号</h2>
          <p>登录后可使用 NibChat 官方的知识库（RAG）存储与查询功能。账号密码之外的大模型 API 密钥等敏感信息仍只保存在本机，不会上传。</p>
        </div>
        <div class="settings-card settings-card--padded" id="account-card">
          <div class="setting-row">
            <div class="setting-copy">
              <div class="account-title-row">
                <strong id="account-status-title">尚未登录</strong>
                <button class="account-inline-edit" id="account-change-username-toggle" type="button" hidden>修改用户名</button>
              </div>
              <span id="account-status-hint">登录后可在对话里使用官方知识库</span>
            </div>
            <span class="setting-status setting-status--off" id="account-status-badge">未登录</span>
          </div>
          <div id="account-logged-in" hidden>
            <p class="path-hint" id="account-user-line"></p>
            <div class="model-actions">
              <button class="plain-button test-button" id="account-refresh" type="button">
                <span class="button-label">刷新状态</span>
                <span class="button-spinner" aria-hidden="true"></span>
              </button>
              <button class="plain-button" id="account-knowledge" type="button">知识库</button>
              <button class="plain-button" id="account-change-toggle" type="button">修改密码</button>
              <button class="plain-button" id="account-logout" type="button">退出登录</button>
            </div>
            <div id="account-change-username-form" hidden>
              <div class="setting-field">
                <label for="account-change-username-input">新用户名</label>
                <input id="account-change-username-input" type="text" spellcheck="false" autocomplete="username" placeholder="3–32 位字母、数字或下划线" />
              </div>
              <div class="model-actions">
                <button class="primary-button" id="account-change-username-submit" type="button">保存用户名</button>
              </div>
            </div>
            <div id="account-change-form" hidden>
              <div class="setting-field">
                <label for="account-change-old">当前密码</label>
                <input id="account-change-old" type="password" autocomplete="current-password" placeholder="当前密码" />
              </div>
              <div class="setting-field">
                <label for="account-change-new">新密码</label>
                <input id="account-change-new" type="password" autocomplete="new-password" placeholder="至少 8 位" />
              </div>
              <div class="setting-field">
                <label for="account-change-confirm">确认新密码</label>
                <input id="account-change-confirm" type="password" autocomplete="new-password" placeholder="再输入一次新密码" />
              </div>
              <div class="model-actions">
                <button class="primary-button" id="account-change-submit" type="button">保存新密码</button>
              </div>
            </div>
          </div>
          <div id="account-logged-out">
            <div class="account-tabs" role="tablist" aria-label="账号">
              <button class="account-tab is-active" id="account-tab-login" type="button" role="tab" aria-selected="true" aria-controls="account-forms" aria-expanded="true">登录</button>
              <button class="account-tab" id="account-tab-register" type="button" role="tab" aria-selected="false" aria-controls="account-forms" aria-expanded="true">注册</button>
              <button class="account-tab" id="account-tab-reset" type="button" role="tab" aria-selected="false" aria-controls="account-forms" aria-expanded="true">找回密码</button>
            </div>
            <div class="account-forms" id="account-forms">
            <div id="account-login-form" class="account-form">
              <div class="setting-field">
                <label for="account-login-email">邮箱</label>
                <div class="account-email-wrap">
                  <input id="account-login-email" type="email" spellcheck="false" autocomplete="username" placeholder="注册邮箱" />
                  <button class="account-switch" id="account-switch" type="button" hidden aria-label="已保存账号" title="已保存账号" aria-haspopup="menu" aria-expanded="false">
                    <svg viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m6 9 6 6 6-6" /></svg>
                  </button>
                </div>
              </div>
              <div class="setting-field">
                <label for="account-login-password">密码</label>
                <input id="account-login-password" type="password" autocomplete="current-password" placeholder="密码" />
              </div>
              <div class="model-actions account-login-actions">
                <div class="account-login-tools">
                  <label class="account-remember">
                    <input type="checkbox" id="account-remember-password" />
                    <span>记住密码</span>
                  </label>
                  <button class="account-link" id="account-forgot" type="button">忘记密码？</button>
                </div>
                <button class="primary-button" id="account-login-submit" type="button">登录</button>
              </div>
            </div>
            <div id="account-register-form" class="account-form" hidden>
              <div class="setting-field">
                <label for="account-register-username">用户名（可选）</label>
                <input id="account-register-username" type="text" spellcheck="false" autocomplete="username" placeholder="留空将按邮箱自动生成" />
              </div>
              <div class="setting-field">
                <label for="account-register-email">邮箱</label>
                <input id="account-register-email" type="email" spellcheck="false" autocomplete="email" placeholder="用于接收验证码" />
              </div>
              <div class="setting-field">
                <label for="account-register-password">密码</label>
                <div class="key-row">
                  <input id="account-register-password" type="password" autocomplete="new-password" placeholder="至少 8 位" />
                  <button class="plain-button" id="account-register-send" type="button">发送验证码</button>
                </div>
              </div>
              <div class="setting-field">
                <label for="account-register-code">邮箱验证码</label>
                <input id="account-register-code" type="text" inputmode="numeric" autocomplete="one-time-code" placeholder="6 位数字" />
              </div>
              <div class="model-actions">
                <button class="primary-button" id="account-register-submit" type="button">注册并登录</button>
              </div>
            </div>
            <div id="account-reset-form" class="account-form" hidden>
              <div class="setting-field">
                <label for="account-reset-email">注册邮箱</label>
                <div class="key-row">
                  <input id="account-reset-email" type="email" spellcheck="false" autocomplete="email" placeholder="注册时使用的邮箱" />
                  <button class="plain-button" id="account-reset-send" type="button">发送验证码</button>
                </div>
              </div>
              <div class="setting-field">
                <label for="account-reset-code">邮箱验证码</label>
                <input id="account-reset-code" type="text" inputmode="numeric" autocomplete="one-time-code" placeholder="6 位数字" />
              </div>
              <div class="setting-field">
                <label for="account-reset-password">新密码</label>
                <input id="account-reset-password" type="password" autocomplete="new-password" placeholder="至少 8 位" />
              </div>
              <div class="model-actions">
                <button class="primary-button" id="account-reset-submit" type="button">重置密码</button>
              </div>
            </div>
            </div>
          </div>
          <p class="settings-error" id="account-error" role="status" hidden></p>
          <p class="settings-note" id="account-note" role="status" hidden></p>
        </div>
      </section>

      <section class="settings-section">
        <div class="settings-section-head">
            <h2>豆包登录</h2>
          <p>登录会在本机打开一个浏览器窗口，登录态只保存在本地。</p>
        <div class="settings-card settings-card--padded">
          <div class="setting-row">
            <div class="setting-copy">
              <strong id="doubao-status-title">尚未登录</strong>
              <span id="doubao-status-hint">点击下方按钮，在弹出的浏览器里登录豆包</span>
            </div>
            <span class="setting-status" id="doubao-status-badge">未登录</span>
          </div>
          <div class="model-actions doubao-actions">
            <button class="plain-button doubao-memory-trigger" id="doubao-memory-trigger" type="button" aria-expanded="false" aria-controls="doubao-memory-panel">豆包记忆</button>
            <button class="primary-button" id="doubao-login" type="button">
              <span class="button-label">登录豆包</span>
              <span class="button-spinner" aria-hidden="true"></span>
            </button>
            <button class="plain-button test-button" id="doubao-check" type="button">
              <span class="button-label">检测登录状态</span>
              <span class="button-spinner" aria-hidden="true"></span>
            </button>
            <button class="plain-button" id="doubao-logout" type="button" hidden>退出登录</button>
          </div>
          <p class="settings-error" id="doubao-error" role="status" hidden></p>
          <p class="settings-note" id="doubao-note" role="status" hidden></p>
          <p class="path-hint" id="doubao-identity-path"></p>
        </div>
        <div class="doubao-memory-panel" id="doubao-memory-panel" inert>
        <div class="settings-card settings-card--padded doubao-memory-card" id="doubao-memory-card">
          <div class="doubao-memory-head">
            <div class="setting-copy">
              <strong>豆包记忆</strong>
              <span id="doubao-memory-hint">登录豆包后可查看账号里的记忆</span>
            </div>
            <label class="setting-switch doubao-memory-switch" id="doubao-memory-switch-wrap">
              <input type="checkbox" id="doubao-memory-switch" role="switch" />
              <span class="setting-switch-track" aria-hidden="true"></span>
              <span class="setting-switch-label" id="doubao-memory-switch-label">记忆开关</span>
            </label>
          </div>
          <div class="memory-list-head doubao-memory-toolbar">
            <span class="field-hint" id="doubao-memory-count">读取中…</span>
            <button class="plain-button" id="doubao-memory-refresh" type="button">刷新</button>
            <button class="plain-button" id="doubao-memory-clear" type="button">清空全部</button>
          </div>
          <div class="memory-list is-expanded doubao-memory-list" id="doubao-memory-list"></div>
          <p class="settings-error" id="doubao-memory-error" role="status" hidden></p>
          <p class="settings-note" id="doubao-memory-note" role="status" hidden></p>
          <p class="field-hint doubao-memory-foot">豆包账号里的记忆，与下方 NibChat 本地记忆分开存储。这里可以查看和删除；新增或修改请在豆包对话里让它记住。</p>
        </div>
        </div>
      </section>

      <section class="settings-section">
        <div class="settings-section-head">
            <h2>模型 API</h2>
          <p>密钥只保存在本机，不写入聊天记录，页面也读不到明文。</p>
        <div class="settings-card settings-card--padded">
          <p class="settings-note" id="model-protocol-hint">
            豆包与 OpenAI 兼容模型都在输入栏的模型菜单里选，每个会话各自记住；下面填的是 OpenAI 兼容接口的配置。
          </p>
          <div class="settings-field-grid">
            <div class="setting-field">
              <label for="model-provider">服务商</label>
              <select id="model-provider">
                <option value="deepseek">DeepSeek</option>
                <option value="custom">自定义（OpenAI 兼容）</option>
              </select>
            </div>
            <div class="setting-field">
              <label for="model-name">模型</label>
              <div class="key-row">
                <input id="model-name" type="text" spellcheck="false" autocomplete="off" placeholder="deepseek-chat" />
                <button class="plain-button test-button" id="model-scan" type="button" aria-haspopup="menu" aria-expanded="false">
                  <span class="button-label">获取列表</span>
                  <span class="button-spinner" aria-hidden="true"></span>
                </button>
              </div>
            </div>
          </div>
          <div class="setting-field">
            <label for="model-base-url">接口地址</label>
            <input id="model-base-url" type="url" spellcheck="false" autocomplete="off" placeholder="https://api.deepseek.com/v1" />
          </div>
          <div class="setting-field">
            <label for="model-api-key">API Key</label>
            <div class="key-row">
              <input id="model-api-key" type="text" spellcheck="false" autocomplete="off" placeholder="sk-..." />
              <button class="plain-button" id="model-key-clear" type="button" hidden>清除</button>
            </div>
            <span class="field-hint" id="model-key-hint">尚未设置</span>
          </div>
          <div class="setting-field" id="model-doubao" hidden>
            <span class="field-hint" id="model-doubao-state"></span>
          </div>
          <div class="model-actions">
            <button class="plain-button preset-trigger" id="model-preset-trigger" type="button" aria-haspopup="menu" aria-expanded="false">预置模型</button>
            <button class="plain-button test-button" id="model-test" type="button">
              <span class="button-label">测试连接</span>
              <span class="button-spinner" aria-hidden="true"></span>
            </button>
            <button class="primary-button" id="model-save" type="button">保存</button>
          </div>
          <p class="settings-error" id="model-error" role="status" hidden></p>
          <p class="settings-note" id="model-test-result" role="status" hidden></p>
          <p class="path-hint" id="model-config-path">读取中…</p>
        </div>
      </section>

      <section class="settings-section">
        <details class="settings-fold">
          <summary class="settings-section-head">
            <h2>全局快捷键</h2>
          <p>NibChat 在后台或托盘时同样有效。点一下开始录制，按 ESC 清空该项。</p>
          </summary>
          <div class="settings-fold-body">
        <div class="settings-card">${shortcutRows}</div>
        <p class="settings-error" id="shortcut-error" role="status" hidden></p>
          </div>
        </details>
      </section>

      <section class="settings-section">
        <details class="settings-fold">
          <summary class="settings-section-head">
            <h2>启动</h2>
          <p>登录系统后自动打开 NibChat，窗口默认收在托盘里，按快捷键随时唤出。</p>
          </summary>
          <div class="settings-fold-body">
        <div class="settings-card settings-card--padded">
          <label class="setting-switch">
            <input type="checkbox" id="autostart-toggle" />
            <span class="setting-switch-track" aria-hidden="true"></span>
            <span class="setting-switch-label">开机自动启动</span>
          </label>
          <p class="settings-error" id="autostart-error" role="status" hidden></p>
        </div>
          </div>
        </details>
      </section>

      <section class="settings-section">
        <details class="settings-fold">
          <summary class="settings-section-head">
            <h2>系统提示词</h2>
          <p>每次对话都会把它放在最前面发给模型。改了只影响 OpenAI 兼容协议；豆包协议把上下文存在服务端，改这里不生效。</p>
          </summary>
          <div class="settings-fold-body">
        <div class="settings-card settings-card--padded">
          <div class="setting-field">
            <textarea id="system-prompt" class="system-prompt-input" spellcheck="false" rows="10"></textarea>
            <span class="field-hint" id="system-prompt-hint">与默认一致</span>
          </div>
          <div class="settings-actions">
            <button class="plain-button" id="system-prompt-reset" type="button">恢复默认</button>
            <button class="primary-button" id="system-prompt-save" type="button">保存</button>
            <span class="settings-error" id="system-prompt-error" role="status" hidden></span>
          </div>
        </div>
          </div>
        </details>
      </section>

      <section class="settings-section">
        <details class="settings-fold">
          <summary class="settings-section-head">
            <h2>文件工具</h2>
          <p>内置的文件读写工具只能访问这个目录及其子目录。上传的附件也会存在这里的 uploads/ 下。</p>
          </summary>
          <div class="settings-fold-body">
        <div class="settings-card settings-card--padded">
          <div class="setting-field">
            <label for="workspace-path">工作目录</label>
            <div class="key-row">
              <input id="workspace-path" type="text" spellcheck="false" autocomplete="off" placeholder="选择目录" />
              <button class="plain-button" id="workspace-browse" type="button" title="选择目录">浏览</button>
              <button class="plain-button" id="workspace-history" type="button" aria-haspopup="menu" aria-expanded="false" title="历史目录">历史</button>
            </div>
            <span class="field-hint" id="workspace-hint">所有相对路径都基于此目录</span>
          </div>
        </div>
          </div>
        </details>
      </section>

      <section class="settings-section">
        <details class="settings-fold">
          <summary class="settings-section-head">
            <h2>MCP 工具服务</h2>
          <p>通过 stdio 启动本机进程，模型可调用其声明的工具。</p>
          </summary>
          <div class="settings-fold-body">
        <div class="settings-card settings-card--padded">
          <p class="mcp-summary" id="mcp-summary">尚未配置任何工具服务</p>
          <div class="mcp-list" id="mcp-list"></div>
          <div class="mcp-presets" id="mcp-presets">
            <p class="mcp-presets-title">不想手填？点一个直接加进来：</p>
            <div class="mcp-preset-grid">${presets}</div>
          </div>
          <details class="mcp-help" id="mcp-help">
            <summary>我要接自己写的程序，怎么填？</summary>
            <div class="mcp-help-body">
              <div class="mcp-step">
                <span class="mcp-step-num">1</span>
                <div>
                  <p><strong>先理解一件事</strong></p>
                  <p>MCP 服务不是「普通的命令行程序」。普通程序跑完就退出；MCP 服务要一直挂着，通过标准输入输出跟 NibChat 收发消息。</p>
                  <p class="mcp-compare">
                    <code>my_exam.exe -upload a.txt</code> <span>← 普通程序，跑完退出，不能直接填</span><br />
                    <code>my_exam-mcp.exe</code> <span>← MCP 服务，一直等待指令，可以填</span>
                  </p>
                </div>
              </div>
              <div class="mcp-step">
                <span class="mcp-step-num">2</span>
                <div>
                  <p><strong>给普通程序套一层外壳</strong></p>
                  <p>写一个几十行的脚本，把 MCP 协议翻译成你的命令行参数。下面是个可运行的完整模板：</p>
                  <pre class="mcp-code">import json, subprocess, sys

TOOLS = [{
    "name": "exam_upload",
    "description": "上传考试结果到服务器",
    "inputSchema": {
        "type": "object",
        "properties": {
            "file": {"type": "string", "description": "本地文件路径"},
            "force": {"type": "boolean", "description": "强制覆盖"}
        },
        "required": ["file"]
    }
}]

def handle(req):
    method = req.get("method")
    if method == "initialize":
        return {"protocolVersion": "2024-11-05",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "exam", "version": "1.0"}}
    if method == "tools/list":
        return {"tools": TOOLS}
    if method == "tools/call":
        args = req["params"]["arguments"]
        cmd = ["my_exam.exe", "-upload", args["file"]]
        if args.get("force"):
            cmd.append("--force")
        out = subprocess.run(cmd, capture_output=True, text=True)
        return {"content": [{"type": "text",
                             "text": out.stdout or out.stderr}]}
    return {}

for line in sys.stdin:
    req = json.loads(line)
    if "id" not in req:
        continue
    print(json.dumps({"jsonrpc": "2.0", "id": req["id"],
                      "result": handle(req)}), flush=True)</pre>
                  <p>保存为 <code>D:\mcp\exam.py</code>，把 <code>cmd = [...]</code> 那行改成你真实的命令。</p>
                </div>
              </div>
              <div class="mcp-step">
                <span class="mcp-step-num">3</span>
                <div>
                  <p><strong>填进下面的表单</strong></p>
                  <p>
                    <code>名称</code>：<code>exam</code>（随便起，工具会显示成 <code>exam__exam_upload</code>）<br />
                    <code>命令</code>：<code>python</code><br />
                    <code>参数</code>：<code>D:\mcp\exam.py</code>
                  </p>
                  <p>然后点「保存并重连」。连上后状态会显示工具数量，模型就能用了。</p>
                </div>
              </div>
              <div class="mcp-step">
                <span class="mcp-step-num">4</span>
                <div>
                  <p><strong>连不上怎么办</strong></p>
                  <p>在终端里直接运行同样的命令：</p>
                  <p><code>python D:\mcp\exam.py</code></p>
                  <p>如果它立刻退出或报错，说明脚本本身有问题；如果它停在那里等你输入，说明正常。此时可以粘贴下面这行测试：</p>
                  <p><code>{"jsonrpc":"2.0","id":1,"method":"tools/list"}</code></p>
                  <p>应该回一行含工具列表的 JSON。</p>
                </div>
              </div>
            </div>
          </details>
          <div class="settings-actions">
            <button class="plain-button" id="mcp-add" type="button">添加服务</button>
            <button class="plain-button" id="mcp-refresh" type="button">重新连接</button>
            <button class="primary-button" id="mcp-save" type="button">保存并重连</button>
            <span class="settings-error" id="mcp-error" role="status" hidden></span>
          </div>
        </div>
          </div>
        </details>
      </section>

      <section class="settings-section">
        <details class="settings-fold">
          <summary class="settings-section-head">
            <h2>技能（Skills）</h2>
          <p>把技能文件夹放进这个目录就能用：每个技能一个子文件夹，里面放 SKILL.md。可以直接在聊天页让 Agent 帮你新建、修改或删除技能。</p>
          </summary>
          <div class="settings-fold-body">
        <div class="settings-card settings-card--padded">
          <div class="setting-field">
            <label for="skills-path">技能目录</label>
            <div class="key-row">
              <input id="skills-path" type="text" readonly spellcheck="false" autocomplete="off" />
              <button class="plain-button" id="skills-open" type="button" title="在资源管理器中打开技能目录">打开文件夹</button>
            </div>
            <span class="field-hint" id="skills-hint">模型能通过文件工具读写这个目录；聊天时可以直接说「把这段步骤存成一个技能」。</span>
          </div>
          <p class="field-hint" id="skills-count"></p>
        </div>
          </div>
        </details>
      </section>

      <section class="settings-section">
        <details class="settings-fold">
          <summary class="settings-section-head">
            <h2>NibChat 本地记忆</h2>
          <p>NibChat 自己保存在本机的长期记忆，跨会话生效、最多 50 条，与豆包账号里的记忆互不相通。</p>
          </summary>
          <div class="settings-fold-body">
        <div class="settings-card settings-card--padded">
          <div class="memory-list-head">
            <span class="field-hint" id="memory-list-count">读取中…</span>
            <button class="plain-button" id="memory-add" type="button">添加一条</button>
            <button class="plain-button" id="memory-clear-all" type="button">清空全部</button>
          </div>
          <div class="memory-list" id="memory-list"></div>
          <p class="settings-error" id="memory-error" role="status" hidden></p>
          <p class="settings-note" id="memory-note" role="status" hidden></p>
        </div>
          </div>
        </details>
      </section>

      <section class="settings-section">
        <details class="settings-fold">
          <summary class="settings-section-head">
            <h2>系统</h2>
          <p>关闭窗口时保持后台运行。</p>
          </summary>
          <div class="settings-fold-body">
        <div class="settings-card">
          <div class="setting-row">
            <div class="setting-copy">
              <strong>当前版本</strong>
              <span>NibChat</span>
            </div>
            <span class="setting-status" id="app-version">—</span>
          </div>
          <div class="setting-row">
            <div class="setting-copy">
              <strong>系统托盘</strong>
              <span>左键切换窗口，右键打开菜单</span>
            </div>
            <span class="setting-status setting-status--on">已启用</span>
          </div>
        </div>
        <div class="memory-card" id="memory-card">
          <div class="memory-head">
            <div class="setting-copy">
              <strong>内存占用</strong>
              <span id="memory-hint">正在读取…</span>
            </div>
            <button class="memory-total" id="memory-refresh" type="button" title="点击刷新">
              <span id="memory-total-value">—</span>
              <svg viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M21 12a9 9 0 1 1-2.64-6.36"/><path d="M21 3v6h-6"/></svg>
            </button>
          </div>
          <div class="memory-bar" id="memory-bar">
            <span class="memory-bar-main" id="memory-bar-main"></span>
            <span class="memory-bar-webview" id="memory-bar-webview"></span>
          </div>
          <div class="memory-legend">
            <span class="memory-dot memory-dot--main"></span><span>主进程 <em id="memory-main-value">—</em></span>
            <span class="memory-dot memory-dot--webview"></span><span>界面 <em id="memory-webview-value">—</em></span>
          </div>
        </div>
          </div>
        </details>
      </section>
      </div>
    </section>
  `;
}
