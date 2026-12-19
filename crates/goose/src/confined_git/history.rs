use super::{ensure, entry, head_tree, json, Path, Repository, Result, Value};

fn valid(path: &Path) -> Result<()> {
    let name = path.to_str().unwrap_or_default();
    ensure!(
        !name.contains('\\')
            && !name.chars().any(char::is_control)
            && name.split('/').all(|part| !matches!(
                part.to_ascii_lowercase().as_str(),
                "" | "." | ".." | ".git" | ".praxis" | ".verdent-trash"
            )),
        "受保护的文件"
    );
    Ok(())
}

pub(crate) fn history(repo: &Repository, limit: usize, skip: usize) -> Result<Value> {
    ensure!(skip <= 100000, "Invalid history offset");
    let mut commits = vec![];
    if head_tree(&repo)?.is_some() {
        let mut walk = repo.revwalk()?;
        walk.push_head()?;
        for id in walk.skip(skip).take(limit.min(100)) {
            let c = repo.find_commit(id?)?;
            let hash = c.id().to_string();
            let author = c.author();
            commits.push(json!({"hash":hash,"shortHash":&hash[..7],"author":author.name().unwrap_or_default(),"email":author.email().unwrap_or_default(),"message":c.summary().unwrap_or_default(),"body":c.body(),"date":chrono::DateTime::from_timestamp(c.time().seconds(),0)}));
        }
    }
    Ok(json!(commits))
}

pub(crate) fn commit_files(
    repo: &Repository,
    hash: &str,
    target: Option<&Path>,
    original: Option<&Path>,
) -> Result<Value> {
    ensure!(hash.len() == 40, "提交 ID 无效");
    let commit = repo.find_commit(git2::Oid::from_str(hash)?)?;
    let tree = commit.tree()?;
    let parent = if commit.parent_count() == 0 {
        None
    } else {
        Some(commit.parent(0)?.tree()?)
    };

    if let Some(path) = target {
        valid(path)?;
        let old = original.unwrap_or(path);
        valid(old)?;
        let mut binary = false;
        let mut load = |tree: Option<&git2::Tree>, p: &Path| -> Result<String> {
            let Some(e) = entry(tree, p)? else {
                return Ok(String::new());
            };
            if e.kind() != Some(git2::ObjectType::Blob) {
                binary = true;
                return Ok(String::new());
            }
            let blob = repo.find_blob(e.id())?;
            if blob.size() > 2 << 20 || blob.is_binary() {
                binary = true;
                return Ok(String::new());
            }
            match std::str::from_utf8(blob.content()) {
                Ok(s) => Ok(s.to_owned()),
                Err(_) => {
                    binary = true;
                    Ok(String::new())
                }
            }
        };
        let original = load(parent.as_ref(), old)?;
        let modified = load(Some(&tree), path)?;
        return Ok(json!({"path":path,"original":original,"modified":modified,"isBinary":binary}));
    }
    let mut opts = git2::DiffOptions::new();
    opts.max_size(2 << 20);
    let mut diff = repo.diff_tree_to_tree(parent.as_ref(), Some(&tree), Some(&mut opts))?;
    ensure!(diff.deltas().len() <= 2000, "本次提交变更文件过多");
    diff.find_similar(Some(
        git2::DiffFindOptions::new().renames(true).rename_limit(100),
    ))?;
    let mut files = vec![];
    for (i, d) in diff.deltas().enumerate() {
        let Some(path) = d.new_file().path() else {
            continue;
        };
        if valid(path).is_err() || path.to_str().is_none() {
            continue;
        }
        let old = d.old_file().path().filter(|p| *p != path);
        if old.is_some_and(|p| valid(p).is_err() || p.to_str().is_none()) {
            continue;
        }
        let patch = git2::Patch::from_diff(&diff, i)?;
        let (_, added, removed) = patch
            .as_ref()
            .map(|p| p.line_stats())
            .transpose()?
            .unwrap_or_default();
        files.push(json!({"path":path,"originalPath":old,"additions":added,"deletions":removed,"isBinary":patch.is_none()}));
    }
    Ok(Value::Array(files))
}

#[test]
fn commit_history_blocks_private_paths() {
    for path in [
        "",
        "../file",
        "/file",
        "x/.GIT/config",
        ".praxis/key",
        "a/.verdent-trash/b",
        "a\\b",
    ] {
        assert!(valid(Path::new(path)).is_err());
    }
    assert!(valid(Path::new("工程/a & b")).is_ok());
}
