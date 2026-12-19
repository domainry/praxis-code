use super::*;

// Bind the UI confirmation to both sides of the unstaged diff.
pub(super) fn version(root: &Dir, repo: &Path, index: &git2::Index, path: &Path) -> Result<String> {
    valid(path)?;
    let base = index
        .get_path(path, 0)
        .map(|entry| (entry.id.to_string(), entry.mode));
    let work = if let Some(m) = stat(root, &repo.join(path))? {
        ensure!(m.is_file(), "只能放弃普通文件的修改");
        let stamp = m
            .modified()?
            .into_std()
            .duration_since(UNIX_EPOCH)?
            .as_nanos();
        #[cfg(unix)]
        let identity = {
            use cap_std::fs::MetadataExt;
            ensure!(m.nlink() == 1, "不能放弃硬链接的更改");
            (m.ino(), m.ctime(), m.ctime_nsec())
        };
        #[cfg(not(unix))]
        let identity = ();
        Some((m.len(), stamp, identity))
    } else {
        None
    };
    Ok(blake3::hash(format!("{base:?}:{work:?}").as_bytes())
        .to_hex()
        .to_string())
}

pub(super) fn restore(
    repo: &Repository,
    root: &Dir,
    req: &Request,
    recycle: impl Fn(&Path) -> io::Result<()>,
) -> Result<Value> {
    let paths = req.paths.as_ref().ok_or_else(denied)?;
    let expected: Vec<String> = serde_json::from_str(req.content.as_deref().ok_or_else(denied)?)?;
    ensure!(
        !paths.is_empty() && paths.len() <= 10000 && paths.len() == expected.len(),
        "文件列表无效"
    );
    let mut index = repo.index()?;
    ensure!(!index.has_conflicts(), "请先解决 Git 冲突");
    let mut opts = StatusOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .exclude_submodules(true);
    let changes: std::collections::HashMap<_, _> = repo
        .statuses(Some(&mut opts))?
        .iter()
        .filter_map(|s| Some((s.path()?.to_owned(), s.status())))
        .collect();
    let mut checkout = git2::build::CheckoutBuilder::new();
    checkout
        .force()
        .disable_pathspec_match(true)
        .update_index(false)
        .overwrite_ignored(false);
    let mut tracked = false;
    let mut trash = vec![];
    let mut seen = std::collections::HashSet::new();
    for (path, token) in paths.iter().zip(expected) {
        ensure!(
            seen.insert(path) && version(root, &req.path, &index, path)? == token,
            "文件已变化，请刷新后重试"
        );
        let name = path.to_str().ok_or_else(denied)?;
        let state = changes
            .get(name)
            .ok_or_else(|| anyhow::anyhow!("文件状态已变化，请刷新后重试"))?;
        if let Some(entry) = index.get_path(path, 0) {
            ensure!(
                matches!(entry.mode, 0o100644 | 0o100755)
                    && state.intersects(Status::WT_MODIFIED | Status::WT_DELETED),
                "无法还原此文件"
            );
            checkout.path(name);
            tracked = true;
        } else {
            ensure!(state.is_wt_new(), "只能移走未跟踪文件");
            trash.push(req.path.join(path));
        }
    }
    if tracked {
        repo.checkout_index(Some(&mut index), Some(&mut checkout))?;
    }
    for path in trash {
        items::trash_path(root, &req.project_dir, &path, &recycle)?;
    }
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn discard_uses_index_and_exact_paths_and_checks_entire_selection() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = tmp.path().canonicalize()?;
        let root = Dir::open_ambient_dir(&base, ambient_authority())?;
        root.create_dir("demo")?;
        let repo = Repository::init(base.join("demo"))?;
        let mut idx = repo.index()?;
        for name in ["file[1]", "file1", "missing"] {
            root.write(format!("demo/{name}"), "staged")?;
            idx.add_path(Path::new(name))?;
            root.write(format!("demo/{name}"), "edited")?;
        }
        idx.write()?;
        root.remove_file("demo/missing")?;
        root.write("demo/new", "temp")?;
        let request = || -> Result<Request> {
            let paths = ["file[1]", "missing", "new"];
            let vers = paths
                .iter()
                .map(|p| version(&root, Path::new("demo"), &idx, Path::new(p)))
                .collect::<Result<Vec<_>>>()?;
            Ok(serde_json::from_value(
                json!({"projectDir":base,"action":"git:discardChanges","path":"demo","paths":paths,"content":json!(vers).to_string()}),
            )?)
        };
        let old = request()?;
        root.write("demo/new", "changed after confirmation")?;
        assert!(restore(&repo, &root, &old, |_| panic!()).is_err());
        assert_eq!(root.read_to_string("demo/file[1]")?, "edited");
        restore(&repo, &root, &request()?, |p| {
            std::fs::rename(p, base.join("recycled"))
        })?;
        assert_eq!(
            root.read_to_string("recycled")?,
            "changed after confirmation"
        );
        assert_eq!(root.read_to_string("demo/file[1]")?, "staged");
        assert_eq!(root.read_to_string("demo/missing")?, "staged");
        assert_eq!(root.read_to_string("demo/file1")?, "edited");
        assert!(repo.index()?.get_path(Path::new("file[1]"), 0).is_some());
        Ok(())
    }
}
