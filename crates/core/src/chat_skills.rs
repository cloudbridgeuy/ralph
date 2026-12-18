use crate::chat::Subagent;
use crate::worker::ATTACHMENTS_DIR;
use serde_json::{json, Value};
use std::borrow::Cow;
use std::path::{Path, PathBuf};

pub const PLUGIN_NAME: &str = "ralph";

pub struct SkillSources<'a> {
    pub cli: &'a [PathBuf],
    pub env: &'a [PathBuf],
    pub config: &'a [PathBuf],
}

pub struct SkillLinks {
    pub links: Vec<(String, PathBuf)>,
    pub dropped: Vec<PathBuf>,
}

pub fn expand_home(path: &Path, home: Option<&Path>) -> PathBuf {
    match (path.strip_prefix("~"), home) {
        (Ok(rest), Some(home)) => home.join(rest),
        _ => path.to_path_buf(),
    }
}

pub fn resolve_skills(sources: &SkillSources, home: Option<&Path>) -> Vec<PathBuf> {
    let chosen = [sources.cli, sources.env, sources.config]
        .into_iter()
        .find(|source| !source.is_empty())
        .unwrap_or_default();
    let mut resolved: Vec<PathBuf> = Vec::new();
    for path in chosen {
        let path = expand_home(path, home);
        if !resolved.contains(&path) {
            resolved.push(path);
        }
    }
    resolved
}

pub fn plan_links(dirs: &[PathBuf]) -> SkillLinks {
    let mut links: Vec<(String, PathBuf)> = Vec::new();
    let mut dropped = Vec::new();
    for dir in dirs {
        let name = dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        match name {
            Some(name) if !links.iter().any(|(taken, _)| *taken == name) => {
                links.push((name, dir.clone()));
            }
            _ => dropped.push(dir.clone()),
        }
    }
    SkillLinks { links, dropped }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatSkill {
    pub name: String,
    pub dir: PathBuf,
    pub skill_md: String,
}

fn split_frontmatter(skill_md: &str) -> Option<(&str, &str)> {
    let rest = skill_md
        .strip_prefix("---\n")
        .or_else(|| skill_md.strip_prefix("---\r\n"))?;
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        let end = offset + line.len();
        if line.trim_end() == "---" {
            let frontmatter = rest[..offset].trim_end_matches(['\r', '\n']);
            return Some((frontmatter, &rest[end..]));
        }
        offset = end;
    }
    None
}

fn strip_frontmatter(skill_md: &str) -> &str {
    split_frontmatter(skill_md).map_or(skill_md, |(_, body)| body)
}

fn frontmatter_field<'a>(frontmatter: &'a str, key: &str) -> Option<&'a str> {
    frontmatter.lines().find_map(|line| {
        if line.starts_with(char::is_whitespace) {
            return None;
        }
        line.strip_prefix(key)
            .and_then(|rest| rest.strip_prefix(':'))
            .map(str::trim)
    })
}

fn yaml_string(value: &str) -> String {
    Value::String(value.to_string()).to_string()
}

pub fn render_agy_subagent(agent: &Subagent) -> String {
    format!(
        "---\nname: {}\ndescription: {}\nmodel: {}\nsubagent: true\nmainAgent: false\n---\n\n{}\n",
        yaml_string(agent.name),
        yaml_string(agent.description),
        agent.agy_model,
        agent.prompt
    )
}

fn is_model_invocation_disabled(frontmatter: &str) -> bool {
    frontmatter_field(frontmatter, "disable-model-invocation")
        .is_some_and(|value| value.eq_ignore_ascii_case("true"))
}

pub fn render_agy_skill(skill: &ChatSkill) -> Option<String> {
    let (frontmatter, body) = match split_frontmatter(&skill.skill_md) {
        Some((fm, body)) => {
            if is_model_invocation_disabled(fm) {
                return None;
            }
            let mut lines: Vec<String> = fm
                .lines()
                .filter(|line| !line.is_empty())
                .map(str::to_string)
                .collect();
            if frontmatter_field(fm, "name").is_none() {
                lines.push(format!("name: {}", yaml_string(&skill.name)));
            }
            if frontmatter_field(fm, "description").is_none() {
                lines.push(format!(
                    "description: {}",
                    yaml_string(&format!("Skill {}", skill.name))
                ));
            }
            (lines.join("\n"), body)
        }
        None => (
            format!(
                "name: {}\ndescription: {}",
                yaml_string(&skill.name),
                yaml_string(&format!("Skill {}", skill.name))
            ),
            skill.skill_md.as_str(),
        ),
    };
    let body = body.trim_start_matches(['\r', '\n']);
    Some(format!(
        "---\n{frontmatter}\n---\n\nBase directory for this skill: {}\n\n{body}",
        skill.dir.display()
    ))
}

pub fn agy_add_dirs(store_dir: &Path, addons_dir: &Path, skills: &[ChatSkill]) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for dir in [store_dir.join(ATTACHMENTS_DIR), addons_dir.to_path_buf()]
        .into_iter()
        .chain(skills.iter().map(|skill| skill.dir.clone()))
    {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

fn render_fx_skill_entry(skill: &ChatSkill) -> Option<String> {
    let description = match split_frontmatter(&skill.skill_md) {
        Some((fm, _)) => {
            if is_model_invocation_disabled(fm) {
                return None;
            }
            frontmatter_field(fm, "description").filter(|value| !value.is_empty())
        }
        None => None,
    };
    let path = skill.dir.join("SKILL.md");
    Some(match description {
        Some(desc) => format!("- {}: {} ({})", skill.name, desc, path.display()),
        None => format!("- {} ({})", skill.name, path.display()),
    })
}

pub fn render_fx_skills(skills: &[ChatSkill]) -> String {
    let entries: Vec<String> = skills.iter().filter_map(render_fx_skill_entry).collect();
    if entries.is_empty() {
        return String::new();
    }
    format!(
        "Configured skills (read SKILL.md in a skill directory when relevant):\n{}",
        entries.join("\n")
    )
}

pub fn append_fx_skills(system: &str, skills: &[ChatSkill]) -> String {
    let catalog = render_fx_skills(skills);
    if catalog.is_empty() {
        system.to_string()
    } else {
        format!("{system}\n\n{catalog}")
    }
}

pub fn expand_slash_command<'a>(message: &'a str, skills: &[ChatSkill]) -> Cow<'a, str> {
    let Some(command) = message.strip_prefix('/') else {
        return Cow::Borrowed(message);
    };
    let (name, args) = command
        .split_once(char::is_whitespace)
        .unwrap_or((command, ""));
    let Some(skill) = skills.iter().find(|skill| skill.name == name) else {
        return Cow::Borrowed(message);
    };
    let args = args.trim();
    let body = strip_frontmatter(&skill.skill_md).trim();
    let mut expanded = format!("Base directory for this skill: {}\n\n", skill.dir.display());
    if body.contains("$ARGUMENTS") {
        expanded.push_str(&body.replace("$ARGUMENTS", args));
    } else {
        expanded.push_str(body);
        if !args.is_empty() {
            expanded.push_str(&format!("\n\nARGUMENTS: {args}"));
        }
    }
    expanded.push_str(&format!("\n\n{message}"));
    Cow::Owned(expanded)
}

pub fn plugin_manifest() -> Value {
    json!({ "name": PLUGIN_NAME })
}

pub fn build_plugin_args(dir: &Path) -> Vec<String> {
    vec![
        "--plugin-dir".to_string(),
        dir.to_string_lossy().into_owned(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(list: &[&str]) -> Vec<PathBuf> {
        list.iter().map(PathBuf::from).collect()
    }

    fn resolve(cli: &[&str], env: &[&str], config: &[&str], home: Option<&str>) -> Vec<PathBuf> {
        resolve_skills(
            &SkillSources {
                cli: &paths(cli),
                env: &paths(env),
                config: &paths(config),
            },
            home.map(Path::new),
        )
    }

    #[test]
    fn cli_beats_env_beats_config() {
        assert_eq!(resolve(&["/c"], &["/e"], &["/f"], None), paths(&["/c"]));
        assert_eq!(resolve(&[], &["/e"], &["/f"], None), paths(&["/e"]));
        assert_eq!(resolve(&[], &[], &["/f"], None), paths(&["/f"]));
        assert!(resolve(&[], &[], &[], None).is_empty());
    }

    #[test]
    fn tilde_expands_only_with_home() {
        assert_eq!(
            resolve(&["~/a", "~", "~x/b"], &[], &[], Some("/h")),
            paths(&["/h/a", "/h", "~x/b"])
        );
        assert_eq!(resolve(&["~/a"], &[], &[], None), paths(&["~/a"]));
    }

    #[test]
    fn dedupe_keeps_first_after_expansion() {
        assert_eq!(
            resolve(&["/h/a", "/b", "~/a"], &[], &[], Some("/h")),
            paths(&["/h/a", "/b"])
        );
    }

    #[test]
    fn duplicate_basenames_are_dropped() {
        let plan = plan_links(&paths(&["/x/show", "/y/show", "/y/other", "/"]));
        assert_eq!(
            plan.links,
            vec![
                ("show".to_string(), PathBuf::from("/x/show")),
                ("other".to_string(), PathBuf::from("/y/other")),
            ]
        );
        assert_eq!(plan.dropped, paths(&["/y/show", "/"]));
    }

    fn skill(skill_md: &str) -> Vec<ChatSkill> {
        vec![ChatSkill {
            name: "show-me".to_string(),
            dir: PathBuf::from("/s/show-me"),
            skill_md: skill_md.to_string(),
        }]
    }

    #[test]
    fn args_append_without_placeholder() {
        let out = expand_slash_command("/show-me  x y ", &skill("---\nname: a\n---\nBody\n"));
        assert_eq!(
            out,
            "Base directory for this skill: /s/show-me\n\nBody\n\nARGUMENTS: x y\n\n/show-me  x y "
        );
    }

    #[test]
    fn args_substitute_placeholder() {
        let out = expand_slash_command("/show-me x", &skill("Do $ARGUMENTS then $ARGUMENTS"));
        assert_eq!(
            out,
            "Base directory for this skill: /s/show-me\n\nDo x then x\n\n/show-me x"
        );
    }

    #[test]
    fn no_args_no_frontmatter() {
        let out = expand_slash_command("/show-me", &skill("Body"));
        assert_eq!(
            out,
            "Base directory for this skill: /s/show-me\n\nBody\n\n/show-me"
        );
    }

    #[test]
    fn frontmatter_is_stripped() {
        let out = expand_slash_command("/show-me", &skill("---\nname: a\n---\nBody"));
        assert!(!out.contains("name: a"));
        assert!(out.contains("Body"));
    }

    #[test]
    fn non_matching_messages_pass_through() {
        let skills = skill("Body");
        for message in ["/other x", "/show-meX", "/", "plain text", " /show-me"] {
            assert_eq!(expand_slash_command(message, &skills), message);
        }
    }

    #[test]
    fn plugin_args_point_at_dir() {
        assert_eq!(build_plugin_args(Path::new("/p")), ["--plugin-dir", "/p"]);
        assert_eq!(plugin_manifest()["name"], "ralph");
    }

    #[test]
    fn render_agy_subagent_quotes_description_and_maps_model_tiers() {
        let rendered: Vec<String> = crate::chat::SUBAGENTS
            .iter()
            .map(render_agy_subagent)
            .collect();
        assert!(rendered[0].contains("name: \"evidence-collector\"\n"));
        assert!(rendered[0].contains("model: flash_lite\n"));
        assert!(rendered[0].contains("subagent: true\nmainAgent: false\n"));
        assert!(rendered[0].contains("description: \"Collects bounded, read-only evidence:"));
        assert!(rendered[1].contains("model: flash\n"));
        assert!(rendered[2].contains("model: pro\n"));
    }

    #[test]
    fn render_agy_skill_keeps_frontmatter_and_adds_base_directory() {
        let rendered =
            render_agy_skill(&skill("---\nname: show-me\ndescription: Demo\n---\nBody\n")[0])
                .unwrap();
        assert_eq!(
            rendered,
            "---\nname: show-me\ndescription: Demo\n---\n\nBase directory for this skill: /s/show-me\n\nBody\n"
        );
    }

    #[test]
    fn render_agy_skill_fills_missing_frontmatter_fields_and_skips_disabled() {
        let no_fm = render_agy_skill(&skill("Body")[0]).unwrap();
        assert!(no_fm.starts_with("---\nname: \"show-me\"\ndescription: \"Skill show-me\"\n---"));
        assert!(no_fm.ends_with("Base directory for this skill: /s/show-me\n\nBody"));

        let missing_name =
            render_agy_skill(&skill("---\ndescription: Only desc\n---\nBody")[0]).unwrap();
        assert!(missing_name.contains("description: Only desc\n"));
        assert!(missing_name.contains("name: \"show-me\"\n"));

        let disabled = render_agy_skill(
            &skill(
                "---\nname: show-me\ndescription: Demo\ndisable-model-invocation: true\n---\nBody",
            )[0],
        );
        assert_eq!(disabled, None);
    }

    #[test]
    fn agy_add_dirs_lists_attachments_addons_and_deduped_skills() {
        let skills = vec![
            ChatSkill {
                name: "one".to_string(),
                dir: PathBuf::from("/skills/one"),
                skill_md: String::new(),
            },
            ChatSkill {
                name: "dup".to_string(),
                dir: PathBuf::from("/s/attachments"),
                skill_md: String::new(),
            },
        ];
        assert_eq!(
            agy_add_dirs(Path::new("/s"), Path::new("/s/chat-1/agy"), &skills),
            paths(&["/s/attachments", "/s/chat-1/agy", "/skills/one"])
        );
    }

    #[test]
    fn render_fx_skills_exposes_enabled_skills_and_skips_disabled() {
        let skills = vec![
            ChatSkill {
                name: "visible".to_string(),
                dir: PathBuf::from("/skills/visible"),
                skill_md: "---\nname: visible\ndescription: Visible demo\n---\nBody\n".to_string(),
            },
            ChatSkill {
                name: "plain".to_string(),
                dir: PathBuf::from("/skills/plain"),
                skill_md: "No frontmatter".to_string(),
            },
            ChatSkill {
                name: "manual".to_string(),
                dir: PathBuf::from("/skills/manual"),
                skill_md: "---\ndisable-model-invocation: true\ndescription: Hidden\n---\nManual\n"
                    .to_string(),
            },
        ];
        let rendered = render_fx_skills(&skills);
        assert!(rendered.contains("- visible: Visible demo (/skills/visible/SKILL.md)"));
        assert!(rendered.contains("- plain (/skills/plain/SKILL.md)"));
        assert!(!rendered.contains("manual"));
        assert!(!rendered.contains("Hidden"));
        assert_eq!(append_fx_skills("sys", &[]), "sys");
        assert_eq!(append_fx_skills("sys", &skills[2..]), "sys");
        assert_eq!(
            append_fx_skills("sys", &skills),
            format!("sys\n\n{rendered}")
        );
        assert!(expand_slash_command("/manual", &skills).contains("Manual"));
    }
}
