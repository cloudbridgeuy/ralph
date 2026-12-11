use crate::chat::socket::serve::SocketHandle;
use crate::private_file::write_private;
use crate::warn::warn;
use ralph_core::chat::{build_mcp_args, mcp_config, ImportedServers, SUBAGENTS};
use ralph_core::chat_skills::{
    plan_links, plugin_manifest, render_agy_skill, render_agy_subagent, ChatSkill,
};
use ralph_core::chat_socket::{
    agy_addons_dir, mcp_config_path, recovery_plan, skill_plugin_dir, RuntimeFacts,
};
use ralph_core::claude_leftovers::claude_json;
use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub const SKILLS_ENV: &str = "RALPH_CHAT_SKILLS";

#[derive(Debug, Clone)]
pub struct RuntimeFiles {
    pub files_dir: PathBuf,
    pub mcp_config_file: PathBuf,
    pub mcp_config_bytes: Vec<u8>,
}

pub struct McpConfig {
    pub args: Vec<String>,
    pub files: RuntimeFiles,
}

pub fn write_mcp_config(
    store_dir: &Path,
    files_dir: &Path,
    socket: &Path,
    exe: &Path,
    imported: &ImportedServers,
) -> io::Result<McpConfig> {
    for name in &imported.missing {
        warn(format!(
            "chat: MCP server \"{name}\" not found in ~/.claude.json; continuing without it"
        ));
    }
    let config = mcp_config(exe, store_dir, socket, &imported.servers);
    let bytes = config.to_string().into_bytes();
    let path = write_private(mcp_config_path(files_dir), &bytes)?;
    Ok(McpConfig {
        args: build_mcp_args(&path, &config),
        files: RuntimeFiles {
            files_dir: files_dir.to_path_buf(),
            mcp_config_file: path,
            mcp_config_bytes: bytes,
        },
    })
}

pub fn ensure_runtime_files(
    files: &RuntimeFiles,
    skills: &[ChatSkill],
    socket: Option<&SocketHandle>,
) -> io::Result<()> {
    let socket_exists = socket.is_none_or(|handle| handle.socket_path().exists());
    let plan = recovery_plan(RuntimeFacts {
        files_dir_exists: files.files_dir.is_dir(),
        socket_exists,
        has_skills: !skills.is_empty(),
        skill_plugin_exists: skill_plugin_dir(&files.files_dir)
            .join(".claude-plugin/plugin.json")
            .is_file(),
    });
    if plan.create_files_dir {
        ensure_private_dir(&files.files_dir)?;
    }
    if plan.write_mcp_config {
        write_private(files.mcp_config_file.clone(), &files.mcp_config_bytes)?;
    }
    if plan.write_skill_plugin {
        write_skill_plugin(&files.files_dir, skills)?;
    }
    if plan.rebind_socket {
        if let Some(handle) = socket {
            handle.rebind()?;
        }
    }
    Ok(())
}

pub fn env_skills() -> Vec<PathBuf> {
    std::env::var_os(SKILLS_ENV)
        .map(|value| {
            std::env::split_paths(&value)
                .filter(|path| !path.as_os_str().is_empty())
                .collect()
        })
        .unwrap_or_default()
}

pub fn usable_skills(dirs: Vec<PathBuf>) -> Vec<(PathBuf, String)> {
    dirs.into_iter()
        .filter_map(|dir| {
            let dir = std::path::absolute(&dir).unwrap_or(dir);
            match std::fs::read_to_string(dir.join("SKILL.md")) {
                Ok(skill_md) => Some((dir, skill_md)),
                Err(e) => {
                    warn(format!(
                        "chat: skipping skill {}: cannot read SKILL.md ({e})",
                        dir.display()
                    ));
                    None
                }
            }
        })
        .collect()
}

pub fn link_skills(found: Vec<(PathBuf, String)>) -> Vec<ChatSkill> {
    let dirs: Vec<PathBuf> = found.iter().map(|(dir, _)| dir.clone()).collect();
    let plan = plan_links(&dirs);
    for dir in &plan.dropped {
        warn(format!(
            "chat: skipping skill {}: name already taken by an earlier skill",
            dir.display()
        ));
    }
    plan.links
        .into_iter()
        .filter_map(|(name, dir)| {
            let skill_md = found
                .iter()
                .find(|(found_dir, _)| *found_dir == dir)?
                .1
                .clone();
            Some(ChatSkill {
                name,
                dir,
                skill_md,
            })
        })
        .collect()
}

pub fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    match DirBuilder::new().mode(0o700).recursive(true).create(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
        }
        Err(e) => Err(e),
    }
}

pub fn write_skill_plugin(files_dir: &Path, skills: &[ChatSkill]) -> io::Result<Option<PathBuf>> {
    if skills.is_empty() {
        return Ok(None);
    }
    let plugin = skill_plugin_dir(files_dir);
    let manifest_dir = plugin.join(".claude-plugin");
    let skills_dir = plugin.join("skills");
    ensure_private_dir(files_dir)?;
    ensure_private_dir(&plugin)?;
    ensure_private_dir(&manifest_dir)?;
    ensure_private_dir(&skills_dir)?;
    write_private(
        manifest_dir.join("plugin.json"),
        plugin_manifest().to_string().as_bytes(),
    )?;
    for skill in skills {
        let link = skills_dir.join(&skill.name);
        if fs::symlink_metadata(&link).is_ok() {
            fs::remove_file(&link)?;
        }
        std::os::unix::fs::symlink(&skill.dir, &link)?;
    }
    Ok(Some(plugin))
}

pub fn write_agy_addons(files_dir: &Path, skills: &[ChatSkill]) -> io::Result<PathBuf> {
    let addons = agy_addons_dir(files_dir);
    let agents_root = addons.join(".agents");
    let agents_dir = agents_root.join("agents");
    ensure_private_dir(files_dir)?;
    ensure_private_dir(&addons)?;
    ensure_private_dir(&agents_root)?;
    ensure_private_dir(&agents_dir)?;
    for agent in &SUBAGENTS {
        write_private(
            agents_dir.join(format!("{}.md", agent.name)),
            render_agy_subagent(agent).as_bytes(),
        )?;
    }
    let staged: Vec<(&str, String)> = skills
        .iter()
        .filter_map(|skill| render_agy_skill(skill).map(|text| (skill.name.as_str(), text)))
        .collect();
    if !staged.is_empty() {
        let skills_dir = agents_root.join("skills");
        ensure_private_dir(&skills_dir)?;
        for (name, text) in staged {
            let dir = skills_dir.join(name);
            ensure_private_dir(&dir)?;
            write_private(dir.join("SKILL.md"), text.as_bytes())?;
        }
    }
    Ok(addons)
}

pub fn read_claude_config(config_dir: Option<&Path>) -> serde_json::Value {
    let Some(path) = dirs::home_dir().map(|home| claude_json(config_dir, &home)) else {
        return serde_json::json!({});
    };
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            warn(format!("Failed to parse {}: {e}", path.display()));
            serde_json::json!({})
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => serde_json::json!({}),
        Err(e) => {
            warn(format!("Failed to read {}: {e}", path.display()));
            serde_json::json!({})
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn skill_plugin_lives_inside_store_files_dir_with_private_modes() {
        let root = tempfile::tempdir().unwrap();
        let files_dir = root.path().join("chat-42");
        let skill_dir = root.path().join("demo-skill");
        fs::create_dir(&skill_dir).unwrap();
        let skills = vec![ChatSkill {
            name: "demo".to_string(),
            dir: skill_dir.clone(),
            skill_md: "body".to_string(),
        }];
        let plugin = write_skill_plugin(&files_dir, &skills).unwrap().unwrap();
        assert_eq!(plugin, files_dir.join("plugin"));
        assert_eq!(
            fs::metadata(&plugin).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let manifest = plugin.join(".claude-plugin/plugin.json");
        assert_eq!(
            fs::metadata(&manifest).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::read_link(plugin.join("skills/demo")).unwrap(),
            skill_dir
        );
        // Rewriting over an existing plugin directory succeeds idempotently.
        assert_eq!(
            write_skill_plugin(&files_dir, &skills).unwrap(),
            Some(plugin)
        );
    }

    #[test]
    fn ensure_runtime_files_recreates_deleted_dir_mcp_and_plugin() {
        let root = tempfile::tempdir().unwrap();
        let files_dir = root.path().join("chat-42");
        let skill_dir = root.path().join("demo-skill");
        fs::create_dir(&skill_dir).unwrap();
        let skills = vec![ChatSkill {
            name: "demo".to_string(),
            dir: skill_dir,
            skill_md: "body".to_string(),
        }];
        let files = RuntimeFiles {
            files_dir: files_dir.clone(),
            mcp_config_file: mcp_config_path(&files_dir),
            mcp_config_bytes: br#"{"mcpServers":{}}"#.to_vec(),
        };
        ensure_runtime_files(&files, &skills, None).unwrap();
        assert!(files_dir.is_dir());
        assert_eq!(
            fs::metadata(&files_dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::read(&files.mcp_config_file).unwrap(),
            br#"{"mcpServers":{}}"#
        );
        assert_eq!(
            fs::metadata(&files.mcp_config_file)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert!(skill_plugin_dir(&files_dir)
            .join(".claude-plugin/plugin.json")
            .is_file());
        // Corrupting mcp.json is overwritten on the next turn.
        fs::write(&files.mcp_config_file, b"corrupt").unwrap();
        ensure_runtime_files(&files, &skills, None).unwrap();
        assert!(files_dir.is_dir());
        assert_eq!(
            fs::read(&files.mcp_config_file).unwrap(),
            br#"{"mcpServers":{}}"#
        );
    }

    #[test]
    fn agy_addons_stage_subagents_and_skills_with_private_modes() {
        let root = tempfile::tempdir().unwrap();
        let files_dir = root.path().join("chat-42");
        let skills = vec![
            ChatSkill {
                name: "demo".to_string(),
                dir: root.path().join("demo-skill"),
                skill_md: "---\nname: demo\ndescription: Demo skill\n---\nRun it.\n".to_string(),
            },
            ChatSkill {
                name: "manual".to_string(),
                dir: root.path().join("manual-skill"),
                skill_md:
                    "---\nname: manual\ndescription: Manual only\ndisable-model-invocation: true\n---\nBody\n"
                        .to_string(),
            },
        ];
        let addons = write_agy_addons(&files_dir, &skills).unwrap();
        assert_eq!(addons, files_dir.join("agy"));
        assert_eq!(
            fs::metadata(&addons).unwrap().permissions().mode() & 0o777,
            0o700
        );
        for name in ["evidence-collector", "implementer", "reviser"] {
            let agent = addons.join(format!(".agents/agents/{name}.md"));
            assert!(agent.is_file(), "missing {name}");
            assert_eq!(
                fs::metadata(&agent).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let demo = addons.join(".agents/skills/demo/SKILL.md");
        assert!(demo.is_file());
        assert_eq!(
            fs::metadata(&demo).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let text = fs::read_to_string(&demo).unwrap();
        assert!(text.contains("Base directory for this skill:"));
        assert!(!addons.join(".agents/skills/manual").exists());
        // Rewriting over an existing addons directory succeeds idempotently.
        assert_eq!(write_agy_addons(&files_dir, &skills).unwrap(), addons);
    }
}
