import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

// 风控横幅：把服务端的判定原样交给用户，而不是压成一句"接口可能已变更"。
//
// 依据（2026-11-30 真机抓包）：豆包用 `STREAM_ERROR` 帧下发风控，`error_code`
// 的文案（rate limited）和真正的判定（decision.type = verify）不是一回事，
// 用户该做的动作完全不同，所以按 kind 分开措辞。

const KIND_LABELS = {
  verify: {
    tone: "warn",
    title: "豆包限制了这个账号的这一轮请求",
    // 风控触发条件目前复现不稳定，产品上只做"如实告知 + 给一条反馈通道"：
    // 刷新后重发，反复出现就带诊断信息提 issue。不做自动化解法。
    hint: "刷新窗口（Ctrl+R）后重新发送；反复出现就把诊断信息贴在 issue 里。",
  },
  rate_limited: {
    tone: "warn",
    title: "豆包判定请求过于频繁",
    hint: "等几分钟再试；连着重发只会加重判定。",
  },
  login_expired: {
    tone: "error",
    title: "豆包登录态已失效",
    hint: "到设置页的豆包卡片里重新登录。",
  },
  unknown: {
    tone: "error",
    title: "豆包返回了未识别的错误",
    hint: "刷新后重发；反复出现就带诊断信息提 issue。",
  },
};

const ISSUES_URL = "https://github.com/WeeZHnMin/nibchat/issues/new";

function labelOf(kind) {
  return KIND_LABELS[kind] ?? KIND_LABELS.unknown;
}

function decisionLine(decision) {
  if (!decision) return "";
  // 后端字段名是 kind，但原始报文里叫 type；两个都认，避免以后改名又把前端弄坏。
  const type = decision.type || decision.kind || "";
  return [decision.from, type, decision.subtype, decision.scene]
    .filter(Boolean)
    .join(" · ");
}

function diagnosticText(risk) {
  const lines = [
    "NibChat · 豆包风控诊断",
    `时间：${new Date().toISOString()}`,
    `kind：${risk.kind ?? "-"}`,
    `retryable：${risk.retryable ?? "-"}`,
    `error_code：${risk.errorCode ?? "-"}`,
    `error_msg：${risk.errorMsg || "-"}`,
    `stream：${risk.streamId ?? "-"}`,
  ];
  const decision = risk.decision;
  if (decision) {
    const type = decision.type || decision.kind || "";
    lines.push(
      `decision：from=${decision.from || "-"} type=${type || "-"} ` +
        `subtype=${decision.subtype || "-"} scene=${decision.scene || "-"} ` +
        `code=${decision.code || "-"} log_id=${decision.logId || "-"}`
    );
  }
  return lines.join("\n");
}

async function copyText(text) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

export function initRiskBanner() {
  if (!window.__TAURI_INTERNALS__) return;

  const anchor = document.querySelector("#conversation");
  const host = anchor?.parentElement;
  if (!anchor || !host) return;

  let banner = null;
  let currentKey = null;
  let copyTimer = 0;

  function dismiss({ clear = true } = {}) {
    window.clearTimeout(copyTimer);
    banner?.remove();
    banner = null;
    currentKey = null;
    if (clear) void invoke("doubao_clear_risk").catch(() => {});
  }

  function render(risk) {
    const label = labelOf(risk.kind);
    const element = document.createElement("section");
    element.className = `risk-banner risk-banner--${label.tone}`;
    element.setAttribute("role", "status");
    element.setAttribute("aria-live", "polite");

    const main = document.createElement("div");
    main.className = "risk-banner-main";

    const title = document.createElement("strong");
    title.className = "risk-banner-title";
    title.textContent = label.title;
    main.append(title);

    const message = document.createElement("p");
    message.className = "risk-banner-message";
    const messageText = risk.message || label.hint;
    message.textContent = messageText;
    main.append(message);

    const meta = document.createElement("p");
    meta.className = "risk-banner-meta";
    const metaParts = [];
    // 后端没给 message 时才用 hint 兜底，那就别再在 meta 里重复一遍。
    if (label.hint && label.hint !== messageText) metaParts.push(label.hint);
    const detail = decisionLine(risk.decision);
    if (detail) metaParts.push(detail);
    if (risk.errorCode != null) metaParts.push(`error_code ${risk.errorCode}`);
    if (risk.decision?.logId) metaParts.push(`log_id ${risk.decision.logId}`);
    meta.textContent = metaParts.join(" · ");
    main.append(meta);

    const actions = document.createElement("div");
    actions.className = "risk-banner-actions";

    // 风控目前复现不稳定，产品上只做"如实告知 + 给一条反馈通道"，不做自动化解法。
    const issue = document.createElement("button");
    issue.type = "button";
    issue.className = "plain-button risk-banner-copy";
    issue.textContent = "提交 issue";
    issue.title = "会先把诊断信息复制到剪贴板，再打开 GitHub issue 页面";
    issue.addEventListener("click", async () => {
      const copied = await copyText(diagnosticText(risk));
      try {
        await invoke("open_external", { url: ISSUES_URL });
        issue.textContent = copied ? "已复制，粘贴即可" : "已在浏览器打开";
      } catch (error) {
        issue.textContent = copied ? "已复制诊断" : "打开失败";
        console.warn("[risk] 打开 issue 页面失败", error);
      }
    });

    const copy = document.createElement("button");
    copy.type = "button";
    copy.className = "plain-button risk-banner-copy";
    copy.textContent = "复制诊断";
    copy.addEventListener("click", async () => {
      const ok = await copyText(diagnosticText(risk));
      copy.textContent = ok ? "已复制" : "复制失败";
      window.clearTimeout(copyTimer);
      copyTimer = window.setTimeout(() => {
        copy.textContent = "复制诊断";
      }, 1600);
    });

    const close = document.createElement("button");
    close.type = "button";
    close.className = "icon-button risk-banner-close";
    close.setAttribute("aria-label", "关闭风控提示");
    close.title = "关闭";
    close.textContent = "×";
    close.addEventListener("click", () => dismiss());

    actions.append(issue, copy, close);
    element.append(main, actions);
    return element;
  }

  function show(risk) {
    if (!risk || typeof risk !== "object") return;
    const key = `${risk.kind ?? ""}|${risk.errorCode ?? ""}|${risk.decision?.logId ?? ""}`;
    if (key === currentKey && banner) return;

    banner?.remove();
    banner = render(risk);
    host.insertBefore(banner, anchor);
    currentKey = key;
  }

  void invoke("doubao_risk_state")
    .then((risk) => {
      if (risk) show(risk);
    })
    .catch(() => {});

  void listen("chat://risk", (event) => {
    const risk = event.payload;
    if (risk) show(risk);
  });

  // 只在 dev 构建里挂一个手动入口，方便在控制台直接看样式与文案：
  //   nibChatRiskDemo('verify') / nibChatRiskDemo('rate_limited')
  // 生产构建里 import.meta.env.DEV 为 false，这段不会存在。
  if (import.meta.env.DEV) {
    const demo = {
      verify: {
        kind: "verify",
        retryable: false,
        errorCode: 710022004,
        errorMsg: "rate limited",
        message: "豆包要求这个账号完成身份验证，这一轮没有发给模型。",
        streamId: "demo-stream",
        decision: {
          code: "10000",
          from: "shark_admin",
          type: "verify",
          subtype: "semantic_reasoning",
          scene: "doubao_message_web",
          logId: "20261130095544F63C59B79DADB7EDD8FD",
        },
      },
      rate_limited: {
        kind: "rate_limited",
        retryable: true,
        errorCode: 710022004,
        errorMsg: "rate limited",
        message: "豆包判定请求过于频繁，这一轮没有发给模型。",
        streamId: "demo-stream",
        decision: null,
      },
    };
    window.nibChatRiskDemo = (kind = "verify") => show(demo[kind] ?? demo.verify);
  }
}
