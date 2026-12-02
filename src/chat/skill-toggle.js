import { closeContextMenu, showContextMenu } from "../ui/context-menu";

/// 技能类型就是豆包的 `skill_type`。`ready` 为 false 的先占位，
/// 等把对应的请求字段和返回解析确认清楚再放开。
const SKILLS = [
  { type: 9, label: "音乐生成", ready: true },
  { type: 3, label: "图片生成", ready: false },
  { type: 17, label: "视频生成", ready: false },
];

const STORAGE_KEY = "nibchat.doubao.skill";

let current = null;
let buttonEl = null;
let knownProtocol = null;
let lastProtocol = null;

function load() {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return null;
    const type = Number(raw);
    return SKILLS.some((item) => item.type === type && item.ready) ? type : null;
  } catch {
    return null;
  }
}

function label() {
  const found = SKILLS.find((item) => item.type === current);
  return found ? found.label : "技能";
}

function renderButton() {
  if (!buttonEl) return;
  buttonEl.textContent = label();
  buttonEl.setAttribute("aria-pressed", String(current != null));
  buttonEl.classList.toggle("is-open-mode", current != null);
}

function choose(type) {
  current = type;
  try {
    if (type == null) localStorage.removeItem(STORAGE_KEY);
    else localStorage.setItem(STORAGE_KEY, String(type));
  } catch {
    // localStorage 不可用时只影响「记住上次选择」，不影响本次会话。
  }
  renderButton();
}

/// 当前选中的技能 type，null 表示普通对话。
export function currentSkill() {
  return current;
}

/// 技能只有豆包链路支持。切到 OpenAI 协议时把按钮整个收起来，
/// 让工具栏自然让位给「目录」——那里不该出现一个按了也没用的按钮。
///
/// 另外每次「进入豆包」都把技能清成「无技能」：上一次留下的音乐/图片
/// 技能不该自动套到新的对话上，那会让用户莫名其妙收到一首歌。
/// 只在协议真的发生变化时清，同协议内切模型不动它。
export function syncSkillVisibility(protocol) {
  knownProtocol = protocol;
  if (buttonEl) buttonEl.hidden = protocol !== "doubao";

  if (protocol === "doubao" && lastProtocol !== "doubao") choose(null);
  lastProtocol = protocol;
}

export function initSkillToggle() {
  buttonEl = document.querySelector("#skill-toggle");
  if (!buttonEl) return;

  current = load();

  function openMenu() {
    const rect = buttonEl.getBoundingClientRect();
    buttonEl.setAttribute("aria-expanded", "true");
    const items = [{ label: "无技能", action: () => choose(null) }];
    for (const skill of SKILLS) {
      items.push({
        label: skill.ready ? skill.label : `${skill.label}（敬请期待）`,
        action: () => {
          if (skill.ready) choose(skill.type);
        },
      });
    }
    showContextMenu(rect.left, rect.top - 8, items, { placement: "above" });
    window.addEventListener(
      "pointerdown",
      () => buttonEl.setAttribute("aria-expanded", "false"),
      { once: true },
    );
  }

  buttonEl.addEventListener("click", () => {
    if (buttonEl.getAttribute("aria-expanded") === "true") {
      buttonEl.setAttribute("aria-expanded", "false");
      closeContextMenu();
      return;
    }
    openMenu();
  });

  renderButton();
  // 协议还没确定时先按 OpenAI 藏起来；拿到配置后 syncSkillVisibility 会纠正。
  if (knownProtocol == null) syncSkillVisibility("openai");
}
