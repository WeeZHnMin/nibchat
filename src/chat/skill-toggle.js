import { closeContextMenu, showContextMenu } from "../ui/context-menu";

/// 技能类型就是豆包的 `skill_type`。`ready` 为 false 的先占位，
/// 等把对应的请求字段和返回解析确认清楚再放开。
const SKILLS = [
  { type: 9, label: "音乐生成", ready: true },
  { type: 3, label: "图片生成", ready: false },
  { type: 17, label: "视频生成", ready: false },
];

const STORAGE_KEY = "nibchat.doubao.skill";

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

/// 当前选中的技能 type，null 表示普通对话。
export function currentSkill() {
  return load();
}

/// 调用方最后一次告诉我们的协议。`initSkillToggle` 依赖它判断要不要设默认值，
/// 否则「先拿到配置、后初始化按钮」的顺序会把显示状态又覆盖回隐藏。
let knownProtocol = null;

/// 技能只有豆包链路支持。切到 OpenAI 协议时把按钮整个收起来，
/// 让工具栏自然让位给「目录」——那里不该出现一个按了也没用的按钮。
export function syncSkillVisibility(protocol) {
  knownProtocol = protocol;
  const button = document.querySelector("#skill-toggle");
  if (!button) return;
  button.hidden = protocol !== "doubao";
}

export function initSkillToggle() {
  const button = document.querySelector("#skill-toggle");
  if (!button) return;

  let current = load();

  function label() {
    const found = SKILLS.find((item) => item.type === current);
    return found ? found.label : "技能";
  }

  function render() {
    button.textContent = label();
    button.setAttribute("aria-pressed", String(current != null));
    button.classList.toggle("is-open-mode", current != null);
  }

  function choose(type) {
    current = type;
    try {
      if (type == null) localStorage.removeItem(STORAGE_KEY);
      else localStorage.setItem(STORAGE_KEY, String(type));
    } catch {
      // localStorage 不可用时只影响"记住上次选择"，不影响本次会话。
    }
    render();
  }

  function openMenu() {
    const rect = button.getBoundingClientRect();
    button.setAttribute("aria-expanded", "true");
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
      () => button.setAttribute("aria-expanded", "false"),
      { once: true },
    );
  }

  button.addEventListener("click", () => {
    if (button.getAttribute("aria-expanded") === "true") {
      button.setAttribute("aria-expanded", "false");
      closeContextMenu();
      return;
    }
    openMenu();
  });

  render();
  // 协议还没确定时先按 OpenAI 藏起来；拿到配置后 syncSkillVisibility 会纠正。
  if (knownProtocol == null) syncSkillVisibility("openai");
}
