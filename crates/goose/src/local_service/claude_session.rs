//! Claude Code resumes by session UUID, but forks at an assistant event UUID.
use serde_json::Value;
use std::{fs, path::Path};
use uuid::Uuid;

// Claude discovers CLAUDE.md itself. Pass Deck rules as project data in the
// user message, never as a system prompt or a command-line argument.
pub(super) fn project_rules(root: &Path) -> Result<Option<String>, String> {
    use super::files::search::Root;
    use cap_std::{ambient_authority, fs::Dir};

    let dir = Dir::open_ambient_dir(root, ambient_authority()).map_err(|_| "无法打开项目目录")?;
    let path = Path::new("AGENTS.md");
    match dir.symlink_metadata(path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Ok(meta) if meta.is_file() => {}
        _ => return Err("项目 AGENTS.md 必须是普通文件".into()),
    }
    let text = dir
        .read_text(path, 32 * 1024)
        .ok_or("无法读取项目规则，请确认 AGENTS.md 是不超过 32 KiB 的独立 UTF-8 文件")?;
    Ok((!text.trim().is_empty()).then_some(text))
}

pub(super) fn resume_args(
    args: &mut Vec<String>,
    session: &Path,
    fork_from: Option<&Path>,
) -> Result<Option<Uuid>, String> {
    if let Some(marker) = fork_from {
        if session.try_exists().map_err(|e| e.to_string())? {
            return Err("目标任务已有 Claude Code 会话".into());
        }
        let data = fs::read(marker).map_err(|_| "找不到源任务的 Claude Code 复制点")?;
        let (source, message): (String, String) =
            serde_json::from_slice(&data).map_err(|_| "Claude Code 复制点无效")?;
        let source = Uuid::parse_str(&source).map_err(|_| "Claude Code 源会话标识无效")?;
        let message = Uuid::parse_str(&message).map_err(|_| "Claude Code 消息标识无效")?;
        args.extend([
            "--resume".into(),
            source.to_string(),
            "--fork-session".into(),
            "--resume-session-at".into(),
            message.to_string(),
        ]);
        return Ok(Some(source));
    }
    if session.try_exists().map_err(|e| e.to_string())? {
        let id = fs::read_to_string(session).map_err(|e| e.to_string())?;
        let thread = Uuid::parse_str(id.trim()).map_err(|_| "Claude Code 会话标识无效")?;
        args.extend(["--resume".into(), thread.to_string()]);
    }
    Ok(None)
}

pub(super) fn save(
    session: &Path,
    marker: &Path,
    source: Option<Uuid>,
    result: &Value,
    events: &[String],
) -> Result<(), String> {
    let id = result["session_id"]
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or("Claude Code 未返回有效会话")?;
    if source == Some(id) {
        return Err("Claude Code 未创建独立会话".into());
    }
    // A result UUID is not a transcript message. Never select a nested tool's assistant.
    let assistant = events
        .iter()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|e| {
            e["type"] == "assistant"
                && e["session_id"] == result["session_id"]
                && e["parent_tool_use_id"].is_null()
        });
    if let Some(message) =
        assistant.and_then(|e| e["uuid"].as_str().and_then(|s| Uuid::parse_str(s).ok()))
    {
        let data = serde_json::to_vec(&(id.to_string(), message.to_string()))
            .map_err(|e| e.to_string())?;
        fs::write(marker, data).map_err(|e| e.to_string())?;
    }
    fs::write(session, id.to_string()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fork_is_scoped_to_last_root_assistant_and_resumes_independently() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old");
        let new = dir.path().join("new");
        let marker = dir.path().join("marker");
        let src = Uuid::new_v4();
        let msg = Uuid::new_v4();
        let result =
            json!({"type":"result","session_id":src.to_string(),"uuid":Uuid::new_v4().to_string()});
        let events = [
            json!({"type":"assistant","session_id":src.to_string(),"uuid":Uuid::new_v4().to_string()}).to_string(),
            json!({"type":"assistant","session_id":src.to_string(),"uuid":msg.to_string()}).to_string(),
            json!({"type":"assistant","session_id":src.to_string(),"uuid":Uuid::new_v4().to_string(),"parent_tool_use_id":"nested"}).to_string(),
            json!({"type":"assistant","session_id":Uuid::new_v4().to_string(),"uuid":Uuid::new_v4().to_string()}).to_string(),
            result.to_string(),
        ];
        save(&old, &marker, None, &result, &events).unwrap();
        let mut args = vec![];
        assert_eq!(
            resume_args(&mut args, &new, Some(&marker)).unwrap(),
            Some(src)
        );
        assert_eq!(
            args,
            [
                "--resume",
                &src.to_string(),
                "--fork-session",
                "--resume-session-at",
                &msg.to_string()
            ]
        );
        assert!(save(&new, &marker, Some(src), &result, &events).is_err());
        assert!(!new.exists());
        let child = Uuid::new_v4();
        save(
            &new,
            &dir.path().join("next"),
            Some(src),
            &json!({"session_id":child.to_string()}),
            &[],
        )
        .unwrap();
        assert!(resume_args(&mut vec![], &new, Some(&marker)).is_err());
        assert!(!dir.path().join("next").exists());
        assert_eq!(fs::read_to_string(old).unwrap(), src.to_string());
        let mut args = vec![];
        resume_args(&mut args, &new, None).unwrap();
        assert_eq!(args, ["--resume", &child.to_string()]);
    }
}
