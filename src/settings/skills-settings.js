import { invoke } from "@tauri-apps/api/core";

export function initSkillsSettings() {
  const pathInput = document.querySelector("#skills-path");
  const openButton = document.querySelector("#skills-open");
  const count = document.querySelector("#skills-count");
  const view = document.querySelector("#settings-view");
  if (!pathInput) return;

  async function load() {
    try {
      const [dir, skills] = await Promise.all([
        invoke("get_skills_dir"),
        invoke("list_skills"),
      ]);
      pathInput.value = dir;
      pathInput.title = dir;
      count.textContent = skills.length
        ? `已安装 ${skills.length} 个技能：${skills.map((skill) => skill.name).join("、")}`
        : "还没有安装技能。可以手动放一个文件夹进来，或在聊天页让 Agent 帮你创建。";
    } catch (error) {
      count.textContent = `读取技能目录失败：${error}`;
    }
  }

  openButton?.addEventListener("click", async () => {
    try {
      await invoke("reveal_skills_dir");
    } catch (error) {
      count.textContent = `打开目录失败：${error}`;
    }
  });

  new MutationObserver(() => {
    if (!view.hidden) void load();
  }).observe(view, { attributes: true, attributeFilter: ["hidden"] });

  void load();
}
