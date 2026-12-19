use super::*;

fn parent(dir: &Dir, path: &Path) -> io::Result<Dir> {
    match path.parent().ok_or_else(denied)? {
        p if p.as_os_str().is_empty() => dir.try_clone(),
        p => dir.open_dir(p),
    }
}

// Resolve the parents through capabilities, then publish only the leaf atomically.
fn move_new(from: &Dir, src: &Path, to: &Dir, dest: &Path) -> io::Result<()> {
    let a = parent(from, src)?;
    let b = parent(to, dest)?;
    let name = src.file_name().ok_or_else(denied)?;
    let target = dest.file_name().ok_or_else(denied)?;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use rustix::fs::{renameat_with, RenameFlags};
        renameat_with(&a, name, &b, target, RenameFlags::NOREPLACE)?;
        Ok(())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        if b.symlink_metadata(target).is_ok() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        a.rename(name, &b, target)
    }
}

fn staging(project: &Path) -> io::Result<(tempfile::TempDir, Dir)> {
    let tmp = tempfile::Builder::new()
        .prefix(".deck-item-")
        .tempdir_in(project.parent().ok_or_else(denied)?)?;
    let dir = Dir::open_ambient_dir(tmp.path(), ambient_authority())?;
    Ok((tmp, dir))
}

pub(super) fn trash_item(
    root: &Dir,
    r: &Request,
    recycle: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    trash_path(root, &r.project_dir, &r.path, recycle)
}

pub(super) fn trash_path(
    root: &Dir,
    project: &Path,
    path: &Path,
    recycle: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    // The OS trash API accepts absolute paths only. Never pass it a path that
    // can be redirected by changing a workspace ancestor during the operation.
    let leaf = Path::new(path.file_name().ok_or_else(denied)?);
    let (tmp, dir) = staging(project)?;
    let container = tmp.keep();
    let staged = container.join(leaf);
    let result = move_new(root, path, &dir, leaf).and_then(|()| {
        if let Err(e) = recycle(&staged) {
            if move_new(&dir, leaf, root, path).is_err() {
                return Err(io::Error::other(format!(
                    "无法还原，文件保留在 {}：{e}",
                    staged.display()
                )));
            }
            return Err(e);
        }
        Ok(())
    });
    drop(dir);
    let _ = std::fs::remove_dir(container);
    result
}

pub(super) fn recycle(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        let mut context = trash::TrashContext::default();
        context.set_delete_method(DeleteMethod::NsFileManager);
        context.delete(path).map_err(io::Error::other)
    }
    #[cfg(not(target_os = "macos"))]
    trash::delete(path).map_err(io::Error::other)
}

pub(super) fn transfer(root: &Dir, r: &Request) -> io::Result<()> {
    let dest = r.target.as_ref().ok_or_else(denied)?;
    if dest.starts_with(&r.path) {
        return Err(io::Error::other("不能将项目放入自身"));
    }
    if stat(root, dest)?.is_some() {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, "目标已存在"));
    }
    if r.action == "renameItem" {
        return move_new(root, &r.path, root, dest);
    }
    let (_tmp, dir) = staging(&r.project_dir)?;
    let base = Path::new("copy");
    let mut todo = vec![(r.path.clone(), base.to_path_buf())];
    while let Some((src, target)) = todo.pop() {
        let meta = stat(root, &src)?.ok_or_else(denied)?;
        if meta.is_dir() {
            dir.create_dir(&target)?;
            for entry in root.read_dir(&src)? {
                let name = entry?.file_name();
                todo.push((src.join(&name), target.join(name)));
            }
        } else {
            let mut input = root.open(&src)?;
            #[cfg(unix)]
            {
                use cap_std::fs::MetadataExt;
                if input.metadata()?.nlink() != 1 {
                    return Err(denied());
                }
            }
            let mut output =
                dir.open_with(&target, OpenOptions::new().write(true).create_new(true))?;
            io::copy(&mut input, &mut output)?;
            #[cfg(unix)]
            {
                use cap_std::fs::PermissionsExt;
                output.set_permissions(cap_std::fs::Permissions::from_mode(
                    meta.permissions().mode() & 0o777,
                ))?;
            }
        }
    }
    move_new(&dir, base, root, dest)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copy_and_trash_keep_originals_on_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("workspace");
        std::fs::create_dir(&project).unwrap();
        let root = Dir::open_ambient_dir(&project, ambient_authority()).unwrap();
        root.create_dir_all("src/nested").unwrap();
        root.write("src/nested/file", b"original").unwrap();
        let mut r: Request = serde_json::from_value(
            json!({"projectDir":project,"path":"src","target":"copy","action":"copyItem"}),
        )
        .unwrap();
        execute(&root, &r).unwrap();
        assert_eq!(root.read("copy/nested/file").unwrap(), b"original");
        assert!(execute(&root, &r).is_err());
        r.target = Some("src/subdir".into());
        assert!(execute(&root, &r).is_err());
        r.target = Some("incomplete".into());
        root.create_dir("src/.Git").unwrap();
        assert!(execute(&root, &r).is_err());
        assert!(!root.exists("incomplete"));
        assert!(trash_item(&root, &r, |_| Err(denied())).is_err());
        assert_eq!(root.read("src/nested/file").unwrap(), b"original");
        let recovered = tmp.path().join("removed");
        trash_item(&root, &r, |p| std::fs::rename(p, &recovered)).unwrap();
        assert!(!root.exists("src"));
        assert_eq!(
            std::fs::read(recovered.join("nested/file")).unwrap(),
            b"original"
        );
        r.action = "deleteItem".into();
        for bad in ["", ".", "../removed", ".git", "copy/../copy"] {
            r.path = bad.into();
            assert!(execute(&root, &r).is_err());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&recovered, project.join("escape")).unwrap();
            r.path = "escape/nested/file".into();
            assert!(execute(&root, &r).is_err());
        }
    }
}
