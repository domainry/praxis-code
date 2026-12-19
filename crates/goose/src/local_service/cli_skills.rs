//! Native CLI Skill metadata and single-entry previews. The renderer cannot specify a user directory.
use cap_std::{ambient_authority, fs::Dir};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io::Read, path::Path};

#[derive(Debug, Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub(super) enum Agent {
    Codex,
    Claude,
}

#[derive(Serialize)]
pub(super) struct Skill {
    name: String,
    description: String,
    scope: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    markdown: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    revision: Option<String>,
}

pub(super) fn catalog(
    agent: Agent,
    project: Option<&Path>,
    approved: &[String],
    detail: Option<&str>,
) -> Vec<Skill> {
    let mut result = BTreeMap::new();
    if let Some(home) = dirs::home_dir() {
        let (key, default) = match agent {
            Agent::Codex => ("CODEX_HOME", ".codex"),
            Agent::Claude => ("CLAUDE_CONFIG_DIR", ".claude"),
        };
        let config = std::env::var_os(key)
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(default));
        scan(
            &config.join("skills"),
            "user",
            approved,
            detail,
            &mut result,
        );
        if matches!(agent, Agent::Codex) {
            scan(
                &home.join(".agents/skills"),
                "user",
                approved,
                detail,
                &mut result,
            );
        }
    }
    if let Some(root) = project {
        scan(
            &root.join(".agents/skills"),
            "project",
            approved,
            detail,
            &mut result,
        );
        if matches!(agent, Agent::Claude) {
            scan(
                &root.join(".claude/skills"),
                "claude-project",
                approved,
                detail,
                &mut result,
            );
        }
    }
    result.into_values().collect()
}

fn scan(
    path: &Path,
    scope: &'static str,
    approved: &[String],
    detail: Option<&str>,
    out: &mut BTreeMap<String, Skill>,
) {
    if path.canonicalize().as_deref().ok() != Some(path) {
        return;
    }
    let Ok(dir) = Dir::open_ambient_dir(path, ambient_authority()) else {
        return;
    };
    let Ok(entries) = dir.entries() else { return };
    for item in entries.flatten() {
        let Ok(name) = item.file_name().into_string() else {
            continue;
        };
        if detail.is_some_and(|requested| requested != name) {
            continue;
        }
        if !item.file_type().is_ok_and(|t| t.is_dir())
            || name.is_empty()
            || name.len() > 100
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        {
            continue;
        }
        if name
            .strip_prefix("plugin-")
            .is_some_and(|id| !approved.iter().any(|p| p == id || p == "*"))
        {
            continue;
        }
        let Some((description, markdown)) = metadata(&dir, &name, detail.is_some()) else {
            continue;
        };
        out.insert(
            name.clone(),
            Skill {
                name,
                description,
                scope,
                revision: None,
                markdown,
            },
        );
    }
}

pub(super) fn metadata(dir: &Dir, name: &str, detail: bool) -> Option<(String, Option<String>)> {
    let file = Path::new(name).join("SKILL.md");
    if !dir.symlink_metadata(&file).ok()?.is_file() {
        return None;
    }
    let handle = dir.open(file).ok()?;
    #[cfg(unix)]
    {
        use cap_std::fs::MetadataExt;
        if handle.metadata().ok()?.nlink() != 1 {
            return None;
        }
    }
    let mut bytes = Vec::new();
    let limit = if detail { 256 * 1024 + 1 } else { 16384 };
    handle.take(limit).read_to_end(&mut bytes).ok()?;
    if bytes.is_empty() {
        return None;
    }
    let markdown = if detail && bytes.len() <= 256 * 1024 {
        std::str::from_utf8(&bytes)
            .ok()
            .filter(|s| !s.contains('\0') && super::prompt_contains_blocked_secret(s).is_none())
            .map(str::to_owned)
    } else {
        None
    };
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(16384)]).replace("\r\n", "\n");
    let Some(header) = text
        .strip_prefix("---\n")
        .and_then(|s| s.split_once("\n---"))
    else {
        return Some((String::new(), markdown));
    };
    let meta: serde_yaml::Value = serde_yaml::from_str(header.0).ok()?;
    if meta["user-invocable"].as_bool() == Some(false) {
        return None;
    }
    Some((
        meta["description"]
            .as_str()
            .unwrap_or_default()
            .chars()
            .take(200)
            .collect(),
        markdown,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn previews_only_the_requested_approved_skill() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        for name in ["one", "two", "plugin-paid", "hidden", "large", "secret"] {
            std::fs::create_dir(base.join(name)).unwrap();
            let body = match name {
                "hidden" => "---\nuser-invocable: false\n---\nhidden".into(),
                "large" => "x".repeat(256 * 1024 + 1),
                "secret" => "ghp_blocked".into(),
                _ => format!("body of {name}"),
            };
            std::fs::write(base.join(name).join("SKILL.md"), body).unwrap();
        }
        #[cfg(unix)]
        {
            std::fs::create_dir(base.join("link")).unwrap();
            std::os::unix::fs::symlink(base.join("one/SKILL.md"), base.join("link/SKILL.md"))
                .unwrap();
        }
        for name in [
            "one",
            "plugin-paid",
            "hidden",
            "../one",
            "large",
            "secret",
            "link",
        ] {
            let mut out = BTreeMap::new();
            scan(&base, "project", &[], Some(name), &mut out);
            if name == "one" {
                assert_eq!(out.len(), 1);
                assert_eq!(out["one"].markdown.as_deref(), Some("body of one"));
            } else {
                assert!(out.values().all(|item| item.markdown.is_none()));
            }
        }
    }

    #[test]
    fn lists_only_invocable_metadata_and_respects_project_precedence() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        for (name, header) in [
            ("sample", "description: sample"),
            ("hidden", "user-invocable: false"),
            ("plugin-paid", "description: paid"),
        ] {
            std::fs::create_dir(base.join(name)).unwrap();
            std::fs::write(
                base.join(name).join("SKILL.md"),
                format!("---\n{header}\n---\nprivate body"),
            )
            .unwrap();
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(base.join("sample"), base.join("linked")).unwrap();
            std::fs::create_dir(base.join("filelink")).unwrap();
            std::os::unix::fs::symlink(
                base.join("sample/SKILL.md"),
                base.join("filelink/SKILL.md"),
            )
            .unwrap();
        }
        let mut out = BTreeMap::new();
        scan(&base, "user", &[], None, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out["sample"].description, "sample");
        scan(&base, "project", &["paid".into()], None, &mut out);
        assert_eq!(out.len(), 2);
        assert_eq!(out["sample"].scope, "project");
        assert!(!serde_json::to_string(&out)
            .unwrap()
            .contains("private body"));
    }
}

pub(super) fn catalog_with_packages(
    agent: Agent,
    project: Option<&Path>,
    approved: &[String],
    detail: Option<&str>,
    packages: &Path,
) -> Vec<Skill> {
    let mut rows = BTreeMap::new();
    scan(packages, "deck", &[], detail, &mut rows);
    rows.retain(|name, skill| {
        skill.revision = super::deck_skills::revision(packages, name);
        skill.revision.is_some()
    });
    for skill in catalog(agent, project, approved, detail) {
        rows.insert(skill.name.clone(), skill);
    }
    rows.into_values().collect()
}
