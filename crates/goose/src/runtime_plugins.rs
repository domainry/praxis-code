use crate::providers::private_file::{read_private_text_file, write_private_file};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Mutex,
};

pub(crate) const MEMBER_HOME: &str = "/home/praxis";
static LOCK: Mutex<()> = Mutex::new(());
const CLIENTS: [(&str, &str, &str, &str); 4] = [
    ("codex", "codex", ".agents/skills", "config.toml"),
    ("claude", "claude", ".claude/skills", ".claude.json"),
    (
        "antigravity",
        "agy",
        ".gemini/config/skills",
        ".gemini/config/mcp_config.json",
    ),
    (
        "verdent",
        "verdent-cli",
        ".verdent/skills",
        ".verdent/mcp.json",
    ),
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Plan {
    key: String,
    kind: String,
    version: String,
    digest: String,
    skill: Option<String>,
    tools: Option<BTreeMap<String, String>>,
}

#[derive(Deserialize, Serialize, Clone)]
struct Record {
    kind: String,
    digest: String,
    hash: String,
}
type Records = BTreeMap<String, BTreeMap<String, Record>>;

fn valid_key(k: &str) -> bool {
    k.len() <= 128
        && k.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && k.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
fn valid_digest(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
fn hash(text: &str) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(64);
    for b in Sha256::digest(text.as_bytes()) {
        let _ = write!(out, "{b:02x}");
    }
    out
}
fn read(path: &Path) -> Result<Option<String>> {
    match read_private_text_file(path, 2 << 20) {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
fn executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

struct Layout {
    home: PathBuf,
    codex: PathBuf,
    bin: PathBuf,
}
impl Layout {
    fn managed() -> Self {
        Self {
            home: MEMBER_HOME.into(),
            codex: "/run/praxis-runtime/state/codex".into(),
            bin: "/opt/praxis-coding-agents/node_modules/.bin".into(),
        }
    }
    fn ledger(&self) -> PathBuf {
        self.home.join(".praxis-plugins/installed.json")
    }
    fn records(&self) -> Result<Records> {
        let r: Records =
            serde_json::from_str(&read(&self.ledger())?.unwrap_or_else(|| "{}".into()))?;
        ensure!(r.values().all(|m| m.iter().all(|(key, e)| valid_key(key)
            && valid_digest(&e.digest)
            && valid_digest(&e.hash)
            && matches!(e.kind.as_str(), "skill" | "mcp"))));
        Ok(r)
    }
    fn command(&self, digest: &str) -> PathBuf {
        self.bin.join("managed-mcp").join(digest).join("server")
    }
    fn section(&self, key: &str, e: &Record) -> String {
        format!(
            "\n[mcp_servers.\"praxis-{key}\"]\ncommand = \"{}\"\n",
            self.command(&e.digest).display()
        )
    }
    fn skill_path(&self, directory: &str, key: &str) -> PathBuf {
        self.home
            .join(directory)
            .join(format!("praxis-{key}/SKILL.md"))
    }
    fn codex_config(&self, records: &Records) -> String {
        let mut text = crate::providers::codex_acp::CODEX_RUNTIME_CONFIG.to_owned();
        for (key, e) in records.get("codex").into_iter().flatten() {
            if e.kind == "mcp" && executable(&self.command(&e.digest)) {
                text.push_str(&self.section(key, e));
            } else if e.kind == "skill" {
                let path = self.skill_path(CLIENTS[0].2, key);
                if !matches!(read(&path), Ok(Some(body)) if hash(&body) == e.hash) {
                    // Keep the user's file intact, but exclude a changed managed
                    // skill from discovery when Codex loads the next configuration.
                    text.push_str(&format!(
                        "\n[[skills.config]]\npath = {}\nenabled = false\n",
                        json!(path)
                    ));
                }
            }
        }
        text
    }
    fn update(
        &self,
        index: usize,
        key: &str,
        e: &Record,
        plan: Option<&Plan>,
        records: &Records,
    ) -> Result<bool> {
        let (client, _, skills, config) = CLIENTS[index];
        let old = records.get(client).and_then(|m| m.get(key));
        if e.kind == "skill" {
            let path = self.skill_path(skills, key);
            let text = read(&path)?;
            if let Some(plan) = plan {
                if let Some(current) = &text {
                    ensure!(
                        hash(current) == e.hash
                            || old.is_some_and(|o| o.kind == "skill" && o.hash == hash(current))
                    )
                }
                write_private_file(&path, plan.skill.as_deref().unwrap_or_default())?;
                return Ok(read(&path)?.is_some_and(|v| hash(&v) == e.hash));
            }
            return Ok(text.is_some_and(|v| hash(&v) == e.hash));
        }
        let cmd = self.command(&e.digest);
        if !executable(&cmd) {
            return Ok(false);
        }
        if client == "codex" {
            let path = self.codex.join(config);
            if plan.is_some() {
                let mut next = records.clone();
                next.entry(client.into())
                    .or_default()
                    .insert(key.into(), e.clone());
                let current = read(&path)?;
                let new = self.codex_config(&next);
                if let Some(text) = current {
                    ensure!(text == self.codex_config(records) || text == new)
                }
                write_private_file(&path, &new)?;
            }
            return Ok(read(&path)?.is_some_and(|s| s.contains(&self.section(key, e))));
        }
        let path = self.home.join(config);
        let mut doc: Value = serde_json::from_str(&read(&path)?.unwrap_or_else(|| "{}".into()))?;
        let name = format!("praxis-{key}");
        let entry = |digest: &str| json!({"command":self.command(digest),"args":[]});
        if plan.is_some() {
            let servers = doc
                .as_object_mut()
                .ok_or_else(|| anyhow::anyhow!("invalid config"))?
                .entry("mcpServers")
                .or_insert(json!({}))
                .as_object_mut()
                .ok_or_else(|| anyhow::anyhow!("invalid servers"))?;
            if let Some(current) = servers.get(&name) {
                ensure!(
                    current == &entry(&e.digest)
                        || old.is_some_and(|o| o.kind == "mcp" && *current == entry(&o.digest))
                )
            }
            servers.insert(name.clone(), entry(&e.digest));
            write_private_file(&path, &serde_json::to_string_pretty(&doc)?)?;
            doc = serde_json::from_str(&read(&path)?.unwrap_or_default())?;
        }
        Ok(doc["mcpServers"][name] == entry(&e.digest))
    }
    fn reconcile(&self, mut plan: Option<Plan>) -> Result<Value> {
        let mut records = self.records()?;
        let mut result = Vec::new();
        if let Some(p) = &mut plan {
            ensure!(valid_key(&p.key) && valid_digest(&p.digest) && !p.version.is_empty());
            ensure!(matches!(p.kind.as_str(), "skill" | "mcp"));
            ensure!(records
                .values()
                .all(|r| r.get(&p.key).is_none_or(|e| e.kind == p.kind)));
            if p.kind == "skill" {
                if let Some(text) = p.skill.as_mut().filter(|s| {
                    !s.trim().is_empty() && !s.starts_with("---\n") && !s.starts_with("---\r\n")
                }) {
                    *text = format!(
                        "---\nname: praxis-{}\ndescription: Enterprise skill {}\n---\n\n{}",
                        p.key, p.key, text
                    );
                }
                ensure!(p
                    .skill
                    .as_ref()
                    .is_some_and(|s| !s.trim().is_empty() && s.len() <= 1 << 20))
            } else {
                let tools = p
                    .tools
                    .as_ref()
                    .filter(|t| !t.is_empty())
                    .ok_or_else(|| anyhow::anyhow!("missing tools"))?;
                let binding = self.command(&p.digest).with_file_name("tools.json");
                let expected: BTreeMap<String, String> =
                    serde_json::from_str(&std::fs::read_to_string(binding)?)?;
                ensure!(*tools == expected);
            }
        }
        for (i, (client, bin, _, config)) in CLIENTS.iter().copied().enumerate() {
            let available = executable(&self.bin.join(bin));
            let mut installed = BTreeMap::new();
            let mut failure = false;
            if let Some(p) = plan.as_ref().filter(|_| available) {
                let record = Record {
                    kind: p.kind.clone(),
                    digest: p.digest.clone(),
                    hash: hash(p.skill.as_deref().unwrap_or_default()),
                };
                if self
                    .update(i, &p.key, &record, Some(p), &records)
                    .unwrap_or(false)
                {
                    records
                        .entry(client.into())
                        .or_default()
                        .insert(p.key.clone(), record);
                    write_private_file(&self.ledger(), &serde_json::to_string(&records)?)?;
                } else {
                    failure = true
                }
            }
            if available && client == "codex" && records.contains_key(client) {
                let path = self.codex.join(config);
                let next = self.codex_config(&records);
                if read(&path)?.as_ref() != Some(&next) {
                    write_private_file(&path, &next)?;
                }
            }
            if available {
                for (key, e) in records.get(client).into_iter().flatten() {
                    if self.update(i, key, e, None, &records).unwrap_or(false) {
                        installed.insert(key, &e.digest);
                    }
                }
            }
            result.push(json!({"client":client,"available":available,"installed":installed,"failed":failure}));
        }
        Ok(json!({"clients":result}))
    }
}
pub(crate) fn reconcile(plan: Option<Plan>) -> Result<Value> {
    let _guard = LOCK.lock().map_err(|_| anyhow::anyhow!("plugin lock"))?;
    Layout::managed().reconcile(plan)
}
pub(crate) fn prepare_codex(home: &Path) -> Result<()> {
    let _guard = LOCK.lock().map_err(|_| anyhow::anyhow!("plugin lock"))?;
    let layout = Layout::managed();
    let config = if home == layout.codex {
        layout.codex_config(&layout.records()?)
    } else {
        crate::providers::codex_acp::CODEX_RUNTIME_CONFIG.to_string()
    };
    write_private_file(&home.join("config.toml"), &config)?;
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{symlink, PermissionsExt};
    fn binary(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "test").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fn fixture(dir: &Path) -> Layout {
        let layout = Layout {
            home: dir.join("home"),
            codex: dir.join("codex"),
            bin: dir.join("bin"),
        };
        for (_, bin, _, _) in CLIENTS {
            binary(&layout.bin.join(bin))
        }
        layout
    }
    fn plan() -> Plan {
        Plan {
            key: "demo".into(),
            kind: "skill".into(),
            version: "1".into(),
            digest: "a".repeat(64),
            skill: Some("---\nname: demo\ndescription: Demo\n---\ntest".into()),
            tools: None,
        }
    }
    #[test]
    fn codex_rechecks_persistent_skill_after_state_loss() {
        let d = tempfile::tempdir().unwrap();
        let l = fixture(d.path());
        l.reconcile(Some(plan())).unwrap();
        let skill = l.home.join(".agents/skills/praxis-demo/SKILL.md");
        let config = l.codex.join("config.toml");
        fs::remove_dir_all(&l.codex).unwrap();
        let status = l.reconcile(None).unwrap();
        assert_eq!(status["clients"][0]["installed"]["demo"], plan().digest);
        assert!(!fs::read_to_string(&config)
            .unwrap()
            .contains("[[skills.config]]"));
        fs::write(&skill, "modified").unwrap();
        let status = l.reconcile(None).unwrap();
        assert!(status["clients"][0]["installed"]["demo"].is_null());
        let disabled = fs::read_to_string(&config).unwrap();
        assert!(disabled.contains("enabled = false"));
        assert!(disabled.contains(skill.to_str().unwrap()));
        assert_eq!(fs::read_to_string(&skill).unwrap(), "modified");
        fs::remove_file(&skill).unwrap();
        symlink(&config, &skill).unwrap();
        l.reconcile(None).unwrap();
        assert_eq!(fs::read_to_string(&config).unwrap(), disabled);
    }

    #[test]
    fn actual_files_are_required() {
        let d = tempfile::tempdir().unwrap();
        let l = fixture(d.path());
        for _ in 0..2 {
            let v = l.reconcile(Some(plan())).unwrap();
            for c in v["clients"].as_array().unwrap() {
                assert_eq!(c["installed"]["demo"], plan().digest, "{v}")
            }
        }
        let skill = l.home.join(".claude/skills/praxis-demo/SKILL.md");
        fs::write(&skill, "personal edit").unwrap();
        fs::remove_file(l.bin.join("agy")).unwrap();
        let v = l.reconcile(Some(plan())).unwrap();
        assert_eq!(v["clients"][1]["failed"], true);
        assert_eq!(v["clients"][2]["available"], false);
        assert_eq!(fs::read_to_string(&skill).unwrap(), "personal edit");
        assert!(l
            .reconcile(Some(Plan {
                key: "../bad".into(),
                ..plan()
            }))
            .is_err());
    }
    #[test]
    fn mcp_keeps_other_entries_and_blocks_symlinks() {
        let d = tempfile::tempdir().unwrap();
        let l = fixture(d.path());
        let p = Plan {
            kind: "mcp".into(),
            skill: None,
            tools: Some(BTreeMap::from([("search".into(), "sha".into())])),
            ..plan()
        };
        let cmd = l.command(&p.digest);
        binary(&cmd);
        fs::write(cmd.with_file_name("tools.json"), r#"{"search":"sha"}"#).unwrap();
        let path = l.home.join(".claude.json");
        write_private_file(&path, r#"{"keep":1,"mcpServers":{"existing":{"args":[]}}}"#).unwrap();
        symlink(&path, l.home.join(".verdent")).unwrap();
        let v = l.reconcile(Some(p)).unwrap();
        assert_eq!(v["clients"][3]["failed"], true);
        for c in &v["clients"].as_array().unwrap()[..3] {
            assert_eq!(c["installed"]["demo"], plan().digest, "{v}")
        }
        let doc: Value = serde_json::from_str(&read(&path).unwrap().unwrap()).unwrap();
        assert_eq!(doc["keep"], 1);
        assert!(doc["mcpServers"]["existing"].is_object());
        assert!(l
            .codex_config(&l.records().unwrap())
            .contains("praxis-demo"));
    }
}
