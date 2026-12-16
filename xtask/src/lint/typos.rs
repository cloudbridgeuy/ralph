use crate::prelude::*;

const WORKFLOW: &str = ".github/workflows/ci.yml";

struct Installed {
    path: String,
    version: String,
}

fn pinned(workflow: &str) -> Option<&str> {
    workflow
        .lines()
        .find_map(|line| line.trim().strip_prefix("tool: typos@"))
}

fn mismatch(installed: Option<&Installed>, pinned: &str) -> Option<String> {
    let found = match installed {
        Some(Installed { version, .. }) if version == pinned => return None,
        Some(Installed { path, version }) => format!("typos {version} found at {path}"),
        None => "typos not found".to_string(),
    };
    Some(format!(
        "{found}, CI uses {pinned}: run `cargo install --locked typos-cli@{pinned}` and remove any other typos that comes first on PATH"
    ))
}

async fn stdout_of(program: &str, arg: &str) -> Option<String> {
    let output = tokio::process::Command::new(program)
        .arg(arg)
        .output()
        .await
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

async fn installed() -> Option<Installed> {
    let path = stdout_of("which", "typos").await?;
    let text = stdout_of("typos", "--version").await?;
    let version = text.strip_prefix("typos-cli ").unwrap_or(&text).to_string();
    Some(Installed { path, version })
}

pub async fn run_typos_check(global: &crate::Global) -> super::error::Result<bool> {
    if !global.is_silent() {
        aprintln!("{} {}", p_b("🔧"), p_b("Running typos..."));
    }

    let workflow = std::fs::read_to_string(WORKFLOW)?;
    let Some(pin) = pinned(&workflow) else {
        aprintln!("{} No `tool: typos@<version>` in {}", p_r("❌"), WORKFLOW);
        return Ok(false);
    };
    if let Some(problem) = mismatch(installed().await.as_ref(), pin) {
        aprintln!("{} {}", p_r("❌"), problem);
        return Ok(false);
    }

    let passed = tokio::process::Command::new("typos")
        .status()
        .await?
        .success();
    if !passed {
        aprintln!("{} {}", p_r("❌"), "Typos found");
    } else if !global.is_silent() {
        aprintln!("{} {}", p_g("✅"), "No typos found");
    }
    Ok(passed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(version: &str) -> Installed {
        Installed {
            path: "/opt/bin/typos".into(),
            version: version.into(),
        }
    }

    #[test]
    fn the_pin_is_read_from_the_ci_workflow() {
        assert_eq!(pinned("  with:\n    tool: typos@1.51.1\n"), Some("1.51.1"));
        assert_eq!(pinned("    tool: cargo-rail@0.11.0\n"), None);
    }

    #[test]
    fn an_older_or_missing_typos_names_both_versions_and_the_fix() {
        assert_eq!(mismatch(Some(&at("1.51.1")), "1.51.1"), None);

        let old = mismatch(Some(&at("1.28.3")), "1.51.1").unwrap_or_default();
        assert!(
            old.contains("typos 1.28.3 found at /opt/bin/typos"),
            "{old}"
        );
        assert!(old.contains("typos-cli@1.51.1"), "{old}");

        let missing = mismatch(None, "1.51.1").unwrap_or_default();
        assert!(missing.contains("typos not found"), "{missing}");
        assert!(missing.contains("typos-cli@1.51.1"), "{missing}");
    }
}
