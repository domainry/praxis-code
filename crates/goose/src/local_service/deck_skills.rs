//! Explicitly imported Deck packages. Never write to a CLI profile or project.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{
    fs,
    io::{Cursor, Read, Write},
    path::Path,
};

static MUTATION: std::sync::Mutex<()> = std::sync::Mutex::new(());
type Failure = (StatusCode, Json<Value>);
fn err(reason: &str) -> Failure {
    (StatusCode::BAD_REQUEST, Json(json!({"error":reason})))
}
fn io_error(_: std::io::Error) -> Failure {
    err("无法读写本机技能包")
}
pub(super) fn root(data: &Path, grant: &LocalDeviceGrant) -> PathBuf {
    let key = json!([grant.control_url, grant.tenant_id, grant.user_id]).to_string();
    data.join(format!("deck-skills-{}", blake3::hash(key.as_bytes())))
}

fn valid(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && !name.to_ascii_lowercase().starts_with("plugin-")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub(super) fn revision(dir: &Path, name: &str) -> Option<String> {
    let child = dir.join(name);
    if !valid(name) || child.canonicalize().ok()? != child {
        return None;
    }
    let file = child.join(".deck-id");
    let meta = file.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() != 32 {
        return None;
    }
    let id = fs::read_to_string(file).ok()?;
    id.bytes().all(|b| b.is_ascii_hexdigit()).then_some(id)
}

pub(super) fn expand(
    data: &Path,
    grant: &LocalDeviceGrant,
    prompt: &str,
) -> Result<String, Failure> {
    if !prompt.contains("[[deck-skill:") {
        return Ok(prompt.to_owned());
    }
    let dir = root(data, grant);
    let pattern =
        regex::Regex::new(r"\[\[deck-skill:([a-zA-Z0-9_-]{1,100}):([a-f0-9]{32})\]\]").unwrap();
    let mut output = String::new();
    let mut last = 0;
    for m in pattern.captures_iter(prompt) {
        if revision(&dir, &m[1]).as_deref() != Some(&m[2]) {
            return Err(err("技能已变更，请重新选择"));
        }
        let handle = cap_std::fs::Dir::open_ambient_dir(&dir, cap_std::ambient_authority())
            .map_err(io_error)?;
        let (_, Some(text)) =
            cli_skills::metadata(&handle, &m[1], true).ok_or_else(|| err("无法读取技能"))?
        else {
            return Err(err("无法读取技能正文"));
        };
        if revision(&dir, &m[1]).as_deref() != Some(&m[2]) {
            return Err(err("技能已变更，请重新选择"));
        }
        let token = m.get(0).unwrap();
        output.push_str(&prompt[last..token.start()]);
        output.push_str(&format!(
            "Use the selected skill (resource directory {}):\n{text}\n",
            dir.join(&m[1]).display()
        ));
        if output.len() > 512 * 1024 {
            return Err(err("所选技能内容过长"));
        }
        last = token.end();
    }
    output.push_str(&prompt[last..]);
    Ok(output)
}

fn unpack(encoded: &str) -> Result<(String, Vec<(String, Vec<u8>)>), Failure> {
    let invalid = || err("请选择包含一个 SKILL.md 的有效 .zip 或 .skill 包");
    let bytes = STANDARD.decode(encoded).map_err(|_| invalid())?;
    if bytes.len() > 1024 * 1024 {
        return Err(err("技能压缩包不能超过 1 MiB"));
    }
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| invalid())?;
    if zip.len() > 128 {
        return Err(err("技能包最多包含 128 项"));
    }
    let mut files = Vec::new();
    let mut remaining = 4 * 1024 * 1024u64;
    let mut prefix = None;
    let mut name = None;
    for i in 0..zip.len() {
        let file = zip.by_index(i).map_err(|_| invalid())?;
        let path = std::str::from_utf8(file.name_raw())
            .map_err(|_| invalid())?
            .to_owned();
        if file.is_symlink()
            || path.len() > 240
            || path.trim_end_matches('/').split('/').any(|p| {
                p.is_empty()
                    || p.starts_with('.')
                    || p.ends_with(['.', ' '])
                    || p.contains(['\\', ':'])
                    || p.chars().any(char::is_control)
            })
        {
            return Err(err("技能包包含不安全的路径"));
        }
        if file.is_dir() {
            continue;
        }
        if !file.is_file() || file.size() > remaining {
            return Err(invalid());
        }
        let mut content = Vec::new();
        file.take(remaining + 1)
            .read_to_end(&mut content)
            .map_err(|_| invalid())?;
        remaining = remaining
            .checked_sub(content.len() as u64)
            .ok_or_else(invalid)?;
        if path.rsplit('/').next() == Some("SKILL.md") {
            if prefix.is_some() || content.len() > 256 * 1024 {
                return Err(invalid());
            }
            prefix = Some(path.trim_end_matches("SKILL.md").to_owned());
            let text = std::str::from_utf8(&content)
                .map_err(|_| invalid())?
                .replace("\r\n", "\n");
            if text.contains('\0') || prompt_contains_blocked_secret(&text).is_some() {
                return Err(err("技能正文包含敏感内容或无效字符"));
            }
            let (header, body) = text
                .strip_prefix("---\n")
                .and_then(|s| s.split_once("\n---\n"))
                .ok_or_else(invalid)?;
            if header.len() > 16000 || body.trim().is_empty() {
                return Err(invalid());
            }
            let meta: serde_yaml::Value = serde_yaml::from_str(header).map_err(|_| invalid())?;
            if meta["user-invocable"].as_bool() == Some(false) {
                return Err(err("此技能不允许手动调用"));
            }
            name = Some(
                meta["name"]
                    .as_str()
                    .filter(|s| valid(s))
                    .ok_or_else(|| err("请检查 SKILL.md 的 name 字段"))?
                    .to_owned(),
            );
        }
        files.push((path, content));
    }
    let prefix = prefix.ok_or_else(invalid)?;
    for (path, _) in &mut files {
        *path = path.strip_prefix(&prefix).ok_or_else(invalid)?.to_owned();
    }
    Ok((name.ok_or_else(invalid)?, files))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Request {
    tenant_id: String,
    user_id: String,
    #[serde(flatten)]
    op: Op,
}
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
enum Op {
    Import { archive: String },
    Delete { name: String, revision: String },
}

pub(super) async fn handle(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
    Json(req): Json<Request>,
) -> Result<Json<Value>, Failure> {
    let guard = state.inner.lock().await;
    check_bearer(&headers, &guard.bearer_token)?;
    let denied = || {
        (
            StatusCode::FORBIDDEN,
            Json(json!({"error":"请使用当前授权账号"})),
        )
    };
    let grant = guard.grant.as_ref().ok_or_else(denied)?;
    grant
        .validate_active(now_unix_secs())
        .map_err(|_| denied())?;
    if grant.tenant_id != req.tenant_id || grant.user_id != req.user_id {
        return Err(denied());
    }
    let dir = root(&guard.data_dir, grant);
    drop(guard);
    tokio::task::spawn_blocking(move || change(&dir, req.op))
        .await
        .map_err(|_| err("技能操作失败"))??;
    Ok(Json(json!({"success":true})))
}

fn change(dir: &Path, op: Op) -> Result<(), Failure> {
    fs::create_dir_all(dir).map_err(io_error)?;
    if dir.canonicalize().map_err(io_error)? != dir {
        return Err(err("无效的技能目录"));
    }
    match op {
        Op::Import { archive } => {
            let (name, files) = unpack(&archive)?;
            for agent in [cli_skills::Agent::Codex, cli_skills::Agent::Claude] {
                if !cli_skills::catalog(agent, None, &[], Some(&name)).is_empty() {
                    return Err(err("已有同名 CLI 技能"));
                }
            }
            let temp = tempfile::tempdir_in(dir).map_err(io_error)?;
            for (relative, bytes) in files {
                let file = temp.path().join(relative);
                fs::create_dir_all(file.parent().unwrap()).map_err(io_error)?;
                fs::File::create_new(file)
                    .and_then(|mut f| f.write_all(&bytes))
                    .map_err(io_error)?;
            }
            fs::write(
                temp.path().join(".deck-id"),
                Uuid::new_v4().simple().to_string(),
            )
            .map_err(io_error)?;
            let _guard = MUTATION.lock().map_err(|_| err("请重试"))?;
            let dest = dir.join(name);
            if dest.symlink_metadata().is_ok() {
                return Err(err("已有同名技能，请先删除旧版本"));
            }
            fs::rename(temp.path(), dest).map_err(io_error)?;
        }
        Op::Delete { name, revision: id } => {
            let _guard = MUTATION.lock().map_err(|_| err("请重试"))?;
            if revision(dir, &name).as_deref() != Some(&id) {
                return Err(err("只能删除当前账号导入的原版本技能"));
            }
            fs::remove_dir_all(dir.join(name)).map_err(io_error)?;
        }
    }
    Ok(())
}
