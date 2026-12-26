//! 内置技能目录：`<配置目录>/skills`，每个技能一个子目录，里面放 `SKILL.md`。
//!
//! 技能不注册成工具——模型用现成的文件工具读写目录，提示词里只给目录路径和技能清单。

use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use tauri::AppHandle;

const SKILLS_DIR: &str = "skills";
const SKILL_FILE: &str = "SKILL.md";

const BUILTIN_SKILLS: [(&str, &str); 1] = [(
    "faster-tools",
    include_str!("../../builtin-skills/faster-tools/SKILL.md"),
)];

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillEntry {
    pub id: String,
    pub name: String,
    pub description: String,
    pub path: String,
}

pub fn skills_dir(app: &AppHandle) -> Result<PathBuf, String> {
    crate::app::paths::config_dir(app).map(|dir| dir.join(SKILLS_DIR))
}

pub fn ensure(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = skills_dir(app)?;
    fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    install_builtin(&dir);
    Ok(dir)
}

fn install_builtin(root: &Path) {
    for (id, content) in BUILTIN_SKILLS {
        let folder = root.join(id);
        let file = folder.join(SKILL_FILE);
        if file.exists() {
            continue;
        }
        if fs::create_dir_all(&folder).is_ok() {
            let _ = fs::write(&file, content);
        }
    }
}

fn strip_quotes(value: &str) -> String {
    let trimmed = value.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 {
        let first = bytes[0];
        let last = bytes[bytes.len() - 1];
        if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') {
            return trimmed[1..trimmed.len() - 1].to_string();
        }
    }
    trimmed.to_string()
}

/// 解析 SKILL.md 开头的 `---` frontmatter，只取 name / description 两个字段。
fn parse_frontmatter(text: &str) -> (Option<String>, Option<String>) {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return (None, None);
    }
    let mut name = None;
    let mut description = None;
    for line in lines {
        let trimmed = line.trim();
        if trimmed == "---" {
            break;
        }
        if let Some(value) = trimmed.strip_prefix("name:") {
            name = Some(strip_quotes(value));
        } else if let Some(value) = trimmed.strip_prefix("description:") {
            description = Some(strip_quotes(value));
        }
    }
    (name, description)
}

fn read_skill(root: &Path) -> Vec<SkillEntry> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut list = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let file = path.join(SKILL_FILE);
        let Ok(text) = fs::read_to_string(&file) else {
            continue;
        };
        let id = entry.file_name().to_string_lossy().to_string();
        if id.starts_with('.') {
            continue;
        }
        let (name, description) = parse_frontmatter(&text);
        let name = name
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| id.clone());
        let description = description
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_default();
        list.push(SkillEntry {
            id,
            name,
            description,
            path: file.display().to_string(),
        });
    }
    list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    list
}

pub fn list(app: &AppHandle) -> Vec<SkillEntry> {
    skills_dir(app).map(|dir| read_skill(&dir)).unwrap_or_default()
}

fn render_block(dir: &Path) -> String {
    let dir_text = dir.display().to_string();
    let mut out = format!(
        "关于 NibChat 技能（skills）：\nNibChat 的技能放在目录：{dir_text}\n每个技能是其中的一个子文件夹，例如 {dir_text}\\<技能名>\\{SKILL_FILE}，文件开头可用 --- 包住 name / description 两个字段，正文写这个技能的具体步骤和说明。\n- 用户的问题明显符合某个技能的描述时，先用 read_file 读取那个 {SKILL_FILE} 的完整内容，再按它的说明去做。\n- 用户让你新建、修改、删除或整理技能时，用 write_file / edit_file / delete_files 直接操作上面这个目录里的文件（可以直接使用上面的绝对路径）。\n- 新增或修改技能后，用一句话告诉用户你动的是哪个技能的哪个文件。"
    );
    let entries = read_skill(dir);
    if entries.is_empty() {
        return out;
    }
    out.push_str("\n当前已安装的技能（只列名称和简介，需要时再读取对应 SKILL.md）：");
    for entry in entries {
        if entry.description.is_empty() {
            out.push_str(&format!("\n- {}（{}）", entry.name, entry.path));
        } else {
            out.push_str(&format!("\n- {}：{}（{}）", entry.name, entry.description, entry.path));
        }
    }
    out
}

/// 拼进 system prompt / 每轮 prompt 的技能说明：目录路径始终给出，让模型能通过
/// 文件工具新建、修改、删除技能；已安装的技能列出名称与简介，正文按需读取。
pub fn context_block(app: &AppHandle) -> String {
    match skills_dir(app) {
        Ok(dir) => render_block(&dir),
        Err(_) => String::new(),
    }
}

#[tauri::command]
pub fn get_skills_dir(app: AppHandle) -> Result<String, String> {
    Ok(skills_dir(&app)?.display().to_string())
}

#[tauri::command]
pub fn reveal_skills_dir(app: AppHandle) -> Result<(), String> {
    let dir = ensure(&app)?;
    tauri_plugin_opener::open_path(&dir, None::<&str>)
        .map_err(|error| format!("无法打开目录：{error}"))
}

#[tauri::command]
pub fn list_skills(app: AppHandle) -> Vec<SkillEntry> {
    list(&app)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nibchat-skills-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn frontmatter_is_parsed_from_both_quote_styles() {
        let (name, description) = parse_frontmatter(
            "---\nname: \"代码审查\"\ndescription: '检查改动里的 bug'\n---\n正文",
        );
        assert_eq!(name.as_deref(), Some("代码审查"));
        assert_eq!(description.as_deref(), Some("检查改动里的 bug"));
        assert_eq!(parse_frontmatter("没有 frontmatter"), (None, None));
    }

    #[test]
    fn lists_only_directories_with_skill_file() {
        let root = temp_root("list");
        fs::create_dir_all(root.join("review")).unwrap();
        fs::write(root.join("review").join("SKILL.md"), "---\nname: 代码审查\ndescription: 检查改动\n---\n步骤").unwrap();
        fs::create_dir_all(root.join("empty")).unwrap();
        fs::create_dir_all(root.join("plain")).unwrap();
        fs::write(root.join("plain").join("SKILL.md"), "没有 frontmatter 的技能").unwrap();
        fs::write(root.join("loose.md"), "不是目录").unwrap();

        let skills = read_skill(&root);

        assert_eq!(skills.len(), 2);
        let names: Vec<&str> = skills.iter().map(|skill| skill.name.as_str()).collect();
        assert!(names.contains(&"代码审查"));
        assert!(names.contains(&"plain"));
        assert_eq!(skills[0].name, "plain");
        assert!(skills.iter().any(|skill| skill.name == "代码审查" && skill.description == "检查改动"));
    }

    #[test]
    fn output_is_empty_without_entries_but_rules_stay() {
        let root = temp_root("rules");
        let text = render_block(&root);
        assert!(text.contains("SKILL.md"));
        assert!(text.contains("read_file"));
        assert!(text.contains("write_file"));
        assert!(!text.contains("当前已安装的技能"));
    }
    #[test]
    fn builtin_skill_is_installed_once() {
        let root = temp_root("builtin");
        install_builtin(&root);
        let file = root.join("faster-tools").join(SKILL_FILE);
        assert!(file.is_file());
        fs::write(&file, "用户改过的内容").unwrap();
        install_builtin(&root);
        assert_eq!(fs::read_to_string(&file).unwrap(), "用户改过的内容");
    }

    #[test]
    fn installed_skills_are_listed_with_description() {
        let root = temp_root("listed");
        fs::create_dir_all(root.join("review")).unwrap();
        fs::write(
            root.join("review").join("SKILL.md"),
            "---\nname: 代码审查\ndescription: 检查改动里的 bug\n---\n步骤",
        )
        .unwrap();
        let text = render_block(&root);
        assert!(text.contains("当前已安装的技能"));
        assert!(text.contains("代码审查：检查改动里的 bug"));
    }
}
