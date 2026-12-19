//! Per-turn text changes in a local workspace, including directories without Git.
//! Never stage user files or write a shadow repository. Keep snapshots bounded.
use ignore::WalkBuilder;
use serde::{Deserialize, Serialize};
use similar::{ChangeTag, TextDiff};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::Path,
    time::Duration,
};

const MAX_FILE: u64 = 512 * 1024;
const MAX_SNAPSHOT: usize = 32 * 1024 * 1024;
const MAX_RESULT: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Checkpoint {
    pub files: Vec<Change>,
    pub truncated: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Change {
    path: String,
    original: String,
    modified: String,
    status: String,
    additions: usize,
    deletions: usize,
}
#[derive(Default)]
pub struct Snapshot {
    files: BTreeMap<String, Option<String>>,
    truncated: bool,
}
impl Snapshot {
    pub fn capture(root: &Path) -> Self {
        let mut result = Self::default();
        let mut remaining = MAX_SNAPSHOT;
        let walker = WalkBuilder::new(root)
            .follow_links(false)
            .require_git(false)
            .parents(false)
            .git_global(false)
            .filter_entry(|e| {
                e.depth() == 0
                    || !matches!(
                        e.file_name().to_str(),
                        Some("node_modules" | "target" | "dist" | "build" | "__pycache__" | ".git")
                    )
            })
            .build();
        for entry in walker {
            let Ok(entry) = entry else {
                result.truncated = true;
                continue;
            };
            if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                continue;
            }
            if result.files.len() >= 20000 {
                result.truncated = true;
                break;
            }
            let path = entry.path();
            let Ok(relative) = path.strip_prefix(root) else {
                continue;
            };
            let Some(key) = relative.to_str() else {
                continue;
            };
            if matches!(
                path.extension().and_then(|s| s.to_str()),
                Some("pem" | "key" | "p12" | "pfx")
            ) {
                continue;
            }
            let content = (|| {
                if path.canonicalize().ok()? != path || entry.metadata().ok()?.len() > MAX_FILE {
                    return None;
                }
                let mut bytes = Vec::new();
                std::fs::File::open(path)
                    .ok()?
                    .take(MAX_FILE + 1)
                    .read_to_end(&mut bytes)
                    .ok()?;
                if bytes.len() > remaining || bytes.len() as u64 > MAX_FILE || bytes.contains(&0) {
                    return None;
                }
                remaining -= bytes.len();
                String::from_utf8(bytes).ok()
            })();
            result.files.insert(key.to_owned(), content);
            if remaining == 0 {
                result.truncated = true;
                break;
            }
        }
        result
    }

    pub fn finish(self, root: &Path) -> Checkpoint {
        let after = Self::capture(root);
        let mut result = Checkpoint {
            truncated: self.truncated || after.truncated,
            ..Default::default()
        };
        let paths: BTreeSet<_> = self.files.keys().chain(after.files.keys()).collect();
        let mut remaining = MAX_RESULT;
        for path in paths {
            let a = self.files.get(path);
            let b = after.files.get(path);
            if a == b {
                continue;
            }
            // Never infer a creation/deletion from a partial scan.
            if (a.is_none() && self.truncated)
                || (b.is_none() && after.truncated)
                || matches!(a, Some(None))
                || matches!(b, Some(None))
            {
                result.truncated = true;
                continue;
            }
            let original = a.and_then(Option::as_deref).unwrap_or_default();
            let modified = b.and_then(Option::as_deref).unwrap_or_default();
            let size = original.len() + modified.len();
            if size > remaining || result.files.len() >= 100 {
                result.truncated = true;
                break;
            }
            remaining -= size;
            let diff = TextDiff::configure()
                .timeout(Duration::from_millis(50))
                .diff_lines(original, modified);
            let (mut additions, mut deletions) = (0, 0);
            for change in diff.iter_all_changes() {
                match change.tag() {
                    ChangeTag::Insert => additions += 1,
                    ChangeTag::Delete => deletions += 1,
                    _ => {}
                }
            }
            result.files.push(Change {
                path: path.clone(),
                original: original.to_owned(),
                modified: modified.to_owned(),
                status: if a.is_none() {
                    "A"
                } else if b.is_none() {
                    "D"
                } else {
                    "M"
                }
                .to_owned(),
                additions,
                deletions,
            });
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn non_git_turn_excludes_unchanged_and_private_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::write(root.join("same"), "unchanged").unwrap();
        fs::write(root.join("mod"), "keep\nold\n").unwrap();
        fs::write(root.join("del"), "remove").unwrap();
        let before = Snapshot::capture(&root);
        fs::write(root.join("mod"), "keep\nnew\n").unwrap();
        fs::remove_file(root.join("del")).unwrap();
        fs::write(root.join("add"), "ok").unwrap();
        fs::write(root.join(".env"), "private").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join(".env"), root.join("alias")).unwrap();
        let diff = before.finish(&root);
        assert_eq!(diff.files.len(), 3);
        assert_eq!(diff.files[0].status, "A");
        assert_eq!(diff.files[1].status, "D");
        assert_eq!(diff.files[2].status, "M");
        assert_eq!((diff.files[2].additions, diff.files[2].deletions), (1, 1));
        assert_eq!(diff.files[2].original, "keep\nold\n");
    }
}
