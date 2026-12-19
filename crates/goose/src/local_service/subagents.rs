//! Per-turn CLI roles. The renderer cannot supply config paths or override tool policies.
use super::*;
use std::{collections::HashSet, io::Write};

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub(super) struct Role {
    id: String,
    name: String,
    description: String,
    prompt: String,
    color: String,
    disabled: bool,
}

pub(super) fn parse(text: &str) -> Result<Vec<Role>, &'static str> {
    if text.is_empty() {
        return Ok(vec![]);
    }
    let roles: Vec<Role> = serde_json::from_str(text).map_err(|_| "子代理配置无效")?;
    let mut names = HashSet::new();
    let mut ids = HashSet::new();
    for role in &roles {
        if !Uuid::parse_str(&role.id).is_ok_and(|id| id.to_string() == role.id)
            || role.name.is_empty()
            || role.name.len() > 20
            || !role
                .name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            || role.description.trim().is_empty()
            || role.prompt.trim().is_empty()
            || role.color.len() > 30
            || !role
                .color
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c == b'-')
            || role
                .prompt
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
            || role
                .description
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
            || prompt_contains_blocked_secret(&role.prompt).is_some()
            || prompt_contains_blocked_secret(&role.description).is_some()
        {
            return Err("请检查子代理的名称、描述和提示词");
        }
        if !names.insert(role.name.to_ascii_lowercase()) || !ids.insert(&role.id) {
            return Err("子代理名称或标识重复");
        }
    }
    Ok(roles.into_iter().filter(|r| !r.disabled).collect())
}

impl Role {
    fn key(&self) -> String {
        format!("deck-{}", self.name.to_ascii_lowercase())
    }
}

pub(super) fn claude(roles: &[Role]) -> String {
    let mut agents = json!({});
    for role in roles {
        agents[role.key()] =
            json!({"description":role.description,"prompt":role.prompt,"model":"inherit"});
    }
    agents.to_string()
}

pub(super) fn codex(
    roles: &[Role],
    existing: &Value,
    config: &mut Value,
) -> anyhow::Result<Vec<tempfile::NamedTempFile>> {
    let mut files = Vec::new();
    for role in roles {
        let key = role.key();
        anyhow::ensure!(existing.get(&key).is_none(), "Codex 已配置同名子代理 {key}");
        let mut file = tempfile::Builder::new().suffix(".toml").tempfile()?;
        // A single TOML basic string. No permission/model keys can be injected.
        writeln!(file, "developer_instructions = {}", json!(role.prompt))?;
        config["agents"][&key] = json!({"description":role.description,"config_file":file.path()});
        files.push(file);
    }
    Ok(files)
}

pub(super) fn resolve(roles: &[Role], prompt: &str) -> Result<String, &'static str> {
    if !prompt.contains("[[deck-agent:") {
        return Ok(prompt.to_owned());
    }
    let pattern = regex::Regex::new(r"\[\[deck-agent:([a-f0-9-]{36})\]\]").unwrap();
    let mut out = String::new();
    let mut start = 0;
    for m in pattern.captures_iter(prompt) {
        let role = roles
            .iter()
            .find(|r| r.id == m[1])
            .ok_or("子代理不可用，请检查是否已停用或处于只读模式")?;
        let token = m.get(0).unwrap();
        out.push_str(&prompt[start..token.start()]);
        out.push_str(&format!("请使用子代理 {} 处理以下任务。\n", role.key()));
        start = token.end();
    }
    out.push_str(&prompt[start..]);
    Ok(out)
}
