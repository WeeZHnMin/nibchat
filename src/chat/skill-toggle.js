import { closeContextMenu, showContextMenu } from "../ui/context-menu";

/// 技能类型就是豆包的 `skill_type`。`ready` 为 false 的先占位，
/// 等把对应的请求字段和返回解析确认清楚再放开。
const SKILLS = [
  { type: 9, label: "音乐生成", ready: true },
  { type: 3, label: "图片生成", ready: true },
  { type: 17, label: "视频生成", ready: false },
];

/// 豆包网页版给图片生成提供的模型，名字必须原样传给服务端。
const IMAGE_MODELS = [
  { value: "Seedream 5.5", hint: "旗舰生图" },
  { value: "Seedream 5.0 Pro", hint: "专业出图" },
  { value: "Seedream 5.0 Flash", hint: "专业快速" },
  { value: "Seedream 4.5", hint: "日常生成" },
  { value: "Seedream 4.0", hint: "基础生图" },
];

const DEFAULT_IMAGE_MODEL = "Seedream 5.0 Flash";

const STORAGE_KEY = "nibchat.doubao.skill";
const MODEL_KEY = "nibchat.doubao.imageModel";

let current = null;
let imageModel = DEFAULT_IMAGE_MODEL;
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

function loadImageModel() {
  try {
    const raw = localStorage.getItem(MODEL_KEY);
    return IMAGE_MODELS.some((item) => item.value === raw) ? raw : DEFAULT_IMAGE_MODEL;
  } catch {
    return DEFAULT_IMAGE_MODEL;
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
      }
  renderButton();
}

/// 当前选中的技能 type，null 表示普通对话。
export function currentSkill() {
  return current;
}

export function currentImageModel() {
  return current === 3 ? imageModel : null;
}

/// 技能只支持豆包链路，切到 OpenAI 时把按钮收起来。
///
/// 协议真的切换时清掉已选技能：上次留下的音乐/图片技能不该被自动套到
/// 新对话上，否则用户会莫名其妙收到一首歌。同协议内切模型不动它。
export function syncSkillVisibility(protocol) {
  knownProtocol = protocol;
  const isWork = protocol === "doubao_work";
  if (buttonEl) buttonEl.hidden = protocol !== "doubao";
  for (const selector of ["#permission-toggle", "#workspace-toggle", "#add-attachment"]) {
    const control = document.querySelector(selector);
    if (control) control.hidden = isWork;
  }

  if (protocol === "doubao" && lastProtocol !== "doubao") choose(null);
  lastProtocol = protocol;
}

export function initSkillToggle() {
  buttonEl = document.querySelector("#skill-toggle");
  if (!buttonEl) return;

  current = load();
  imageModel = loadImageModel();

  /// 选完「图片生成」接着让他挑模型，选完就收起——和「选模型后再选推理强度」一致。
  function openImageModelMenu() {
    const rect = buttonEl.getBoundingClientRect();
    buttonEl.setAttribute("aria-expanded", "true");
    const items = IMAGE_MODELS.map((item) => ({
      label: item.value,
      title: item.hint,
      checked: item.value === imageModel,
      action: () => {
        imageModel = item.value;
        try {
          localStorage.setItem(MODEL_KEY, item.value);
        } catch {
        }
        buttonEl.setAttribute("aria-expanded", "false");
      },
    }));
    showContextMenu(rect.left, rect.top - 8, items, { placement: "above" });
    window.addEventListener(
      "pointerdown",
      () => buttonEl.setAttribute("aria-expanded", "false"),
      { once: true },
    );
  }

  function openMenu() {
    const rect = buttonEl.getBoundingClientRect();
    buttonEl.setAttribute("aria-expanded", "true");
    const items = [{ label: "无技能", action: () => choose(null) }];
    for (const skill of SKILLS) {
      items.push({
        label: skill.ready ? skill.label : `${skill.label}（敬请期待）`,
        action: () => {
          if (!skill.ready) return;
          choose(skill.type);
          // 图片生成需要先定模型；等这个菜单关掉再弹下一个。
          if (skill.type === 3) window.setTimeout(openImageModelMenu, 0);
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
    if (knownProtocol == null) syncSkillVisibility("openai");
}
