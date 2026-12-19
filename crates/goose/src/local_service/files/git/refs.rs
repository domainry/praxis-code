use super::*;

pub(super) fn stash(repo: &mut Repository, action: &str, content: Option<&str>) -> Result<Value> {
    let mut entries = Vec::new();
    repo.stash_foreach(|_, message, id| {
        entries.push((*id, message.to_owned()));
        true
    })?;
    if action == "git:stashList" {
        let mut rows = Vec::new();
        for (index, (id, message)) in entries.iter().enumerate() {
            let time = repo.find_commit(*id)?.time().seconds();
            rows.push(json!({"index":index,"hash":id.to_string(),"message":message,"date":chrono::DateTime::from_timestamp(time,0)}));
        }
        return Ok(json!(rows));
    }
    ensure!(
        repo.state() == RepositoryState::Clean && !repo.index()?.has_conflicts(),
        "请先完成当前 Git 操作并解决冲突"
    );
    match action {
        "git:stash" | "git:stashIncludeUntracked" | "git:stashStaged" => {
            let include = action == "git:stashIncludeUntracked";
            let mut opts = StatusOptions::new();
            opts.include_untracked(true).recurse_untracked_dirs(true);
            for file in repo.statuses(Some(&mut opts))?.iter() {
                let status = file.status();
                if !include && status == Status::WT_NEW {
                    continue;
                }
                valid(Path::new(file.path().ok_or_else(denied)?))?;
                // libgit2 resets the entire tracked worktree even with a pathspec.
                if action == "git:stashStaged" {
                    ensure!(
                        !status.intersects(
                            Status::WT_MODIFIED
                                | Status::WT_DELETED
                                | Status::WT_RENAMED
                                | Status::WT_TYPECHANGE
                                | Status::WT_NEW
                                | Status::WT_UNREADABLE
                        ),
                        "存在未暂存的修改，请先处理这些修改或储藏全部跟踪文件"
                    );
                }
            }
            let sig = repo.signature()?;
            let flags = include.then_some(git2::StashFlags::INCLUDE_UNTRACKED);
            repo.stash_save2(&sig, content.filter(|m| !m.trim().is_empty()), flags)?;
        }
        "git:stashDropAll" => {
            let expected: Vec<String> = serde_json::from_str(content.unwrap_or(""))?;
            ensure!(
                entries.iter().map(|(id, _)| id.to_string()).eq(expected),
                "储藏列表已变化，请刷新"
            );
            for index in (0..entries.len()).rev() {
                repo.stash_drop(index)?;
            }
        }
        "git:stashApply" | "git:stashPop" | "git:stashDrop" => {
            let (index, hash): (usize, String) = serde_json::from_str(content.unwrap_or(""))?;
            ensure!(
                entries
                    .get(index)
                    .is_some_and(|(id, _)| id.to_string() == hash),
                "储藏列表已变化，请刷新"
            );
            match action {
                "git:stashApply" => repo.stash_apply(index, None)?,
                "git:stashPop" => repo.stash_pop(index, None)?,
                _ => repo.stash_drop(index)?,
            }
        }
        _ => bail!("无效的储藏操作"),
    }
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::confined_git::branches;
    #[test]
    fn branch_and_stash_round_trip() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut repo = Repository::init(temp.path())?;
        assert_eq!(branches(&repo, true)?["branches"], json!([]));
        let mut config = repo.config()?;
        config.set_str("user.name", "Test")?;
        config.set_str("user.email", "test@example.test")?;
        let sig = repo.signature()?;
        let file = temp.path().join("a");
        let other = temp.path().join("b");
        std::fs::write(&file, "one")?;
        std::fs::write(&other, "other")?;
        let mut index = repo.index()?;
        index.add_path(Path::new("a"))?;
        index.add_path(Path::new("b"))?;
        index.write()?;
        let head = repo.commit(
            Some("HEAD"),
            &sig,
            &sig,
            "base",
            &repo.find_tree(index.write_tree()?)?,
            &[],
        )?;
        assert_eq!(branches(&repo, true)?["branches"][0]["isCurrent"], true);
        repo.set_head_detached(head)?;
        assert_eq!(branches(&repo, true)?["head"]["fullHash"], head.to_string());
        std::fs::write(&file, "two")?;
        index.add_path(Path::new("a"))?;
        index.write()?;
        std::fs::write(&other, "dirty")?;
        assert!(stash(&mut repo, "git:stashStaged", None).is_err());
        assert_eq!(std::fs::read_to_string(&other)?, "dirty");
        std::fs::write(&other, "other")?;
        stash(&mut repo, "git:stashStaged", Some("sample"))?;
        assert_eq!(std::fs::read_to_string(&file)?, "one");
        let rows = stash(&mut repo, "git:stashList", None)?;
        let entry = json!([0, rows[0]["hash"]]).to_string();
        assert!(stash(&mut repo, "git:stashDrop", Some("[0,\"stale\"]")).is_err());
        assert!(stash(&mut repo, "git:stashDropAll", Some("[]")).is_err());
        stash(&mut repo, "git:stashApply", Some(&entry))?;
        assert_eq!(std::fs::read_to_string(&file)?, "two");
        std::fs::write(&file, "one")?;
        stash(&mut repo, "git:stashPop", Some(&entry))?;
        assert_eq!(std::fs::read_to_string(&file)?, "two");
        assert_eq!(stash(&mut repo, "git:stashList", None)?, json!([]));
        Ok(())
    }
}
