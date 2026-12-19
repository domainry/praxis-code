use super::*;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use regex::RegexBuilder;

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Params {
    query: String,
    regex: String,
    ignore_case: bool,
    limit: Option<usize>,
    glob: String,
    exclude_glob: String,
    include_directories: bool,
    file_extensions: Vec<String>,
}

fn filter(pattern: &str) -> io::Result<Gitignore> {
    let mut builder = GitignoreBuilder::new("");
    for item in pattern.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        builder.add_line(None, item).map_err(io::Error::other)?;
    }
    builder.build().map_err(io::Error::other)
}

fn fuzzy(path: &str, query: &str) -> Option<(i64, Vec<(usize, usize)>)> {
    let mut chars = query.chars().peekable();
    let mut highlights = vec![];
    let mut offset = 0;
    let mut score = 0;
    for c in path.chars() {
        let next = offset + c.len_utf16();
        if chars
            .peek()
            .is_some_and(|q| q.to_lowercase().eq(c.to_lowercase()))
        {
            chars.next();
            match highlights.last_mut() {
                Some((_, end)) if *end == offset => {
                    *end = next;
                    score += 10;
                }
                _ => highlights.push((offset, next)),
            }
        }
        offset = next;
    }
    chars
        .next()
        .is_none()
        .then_some((score - offset as i64, highlights))
}

// Both editors use the same matching and limits, with separate confined I/O.
pub(crate) struct Entry {
    pub name: String,
    pub directory: bool,
    pub size: u64,
}

pub(crate) trait Root {
    fn entries_at(&self, path: &Path) -> io::Result<impl Iterator<Item = Entry>>;
    fn read_text(&self, path: &Path, limit: u64) -> Option<String>;
}

impl Root for Dir {
    fn entries_at(&self, path: &Path) -> io::Result<impl Iterator<Item = Entry>> {
        let entries = if path.as_os_str().is_empty() {
            self.entries()?
        } else {
            self.read_dir(path)?
        };
        Ok(entries.flatten().filter_map(move |item| {
            let name = item.file_name().into_string().ok()?;
            let meta = stat(self, &path.join(&name)).ok()??;
            Some(Entry {
                name,
                directory: meta.is_dir(),
                size: meta.len(),
            })
        }))
    }

    fn read_text(&self, path: &Path, limit: u64) -> Option<String> {
        if !stat(self, path).ok()??.is_file() {
            return None;
        }
        let f = self.open(path).ok()?;
        let m = f.metadata().ok()?;
        #[cfg(unix)]
        {
            use cap_std::fs::MetadataExt;
            if m.nlink() != 1 {
                return None;
            }
        }
        if !m.is_file() || m.len() > limit {
            return None;
        }
        read_limited(f, limit)
    }
}

pub(crate) fn read_limited(f: impl Read, limit: u64) -> Option<String> {
    let mut text = String::new();
    f.take(limit + 1).read_to_string(&mut text).ok()?;
    (text.len() as u64 <= limit && !text.contains('\0')).then_some(text)
}

pub(super) fn run(root: &Dir, r: &Request) -> io::Result<Value> {
    let p = r.search.as_ref().ok_or_else(denied)?;
    search(root, &r.project_dir, &r.path, r.action == "grepSearch", p)
}

pub(crate) fn search(
    root: &impl Root,
    project: &Path,
    scope: &Path,
    grep: bool,
    p: &Params,
) -> io::Result<Value> {
    let limit = p.limit.unwrap_or(100).clamp(1, 100);
    let regex = if grep {
        Some(
            RegexBuilder::new(&p.regex)
                .case_insensitive(p.ignore_case)
                .size_limit(2 << 20)
                .build()
                .map_err(io::Error::other)?,
        )
    } else {
        None
    };
    let include = filter(&p.glob)?;
    let exclude = filter(&p.exclude_glob)?;
    let mut stack = vec![(
        scope.to_owned(),
        Vec::<(PathBuf, std::sync::Arc<Gitignore>)>::new(),
    )];
    let mut results = vec![];
    let mut count = 0;
    let mut truncated = false;
    let mut remaining = 50000;
    let mut bytes = 64u64 << 20;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
    'walk: while let Some((dir, mut rules)) = stack.pop() {
        if let Some(text) = root.read_text(&dir.join(".gitignore"), 65536) {
            let mut b = GitignoreBuilder::new("");
            for line in text.lines() {
                let _ = b.add_line(None, line);
            }
            if let Ok(rule) = b.build() {
                rules.push((dir.clone(), rule.into()));
            }
        }
        for Entry {
            name,
            directory: is_dir,
            size,
        } in root.entries_at(&dir)?
        {
            if remaining == 0 || std::time::Instant::now() > deadline {
                truncated = true;
                break 'walk;
            }
            remaining -= 1;
            if name.starts_with('.')
                || matches!(name.as_str(), "node_modules" | "target" | "__pycache__")
            {
                continue;
            }
            let path = dir.join(&name);
            let rel = path.strip_prefix(scope).map_err(io::Error::other)?;
            if exclude.matched(rel, is_dir).is_ignore()
                || rules
                    .iter()
                    .rev()
                    .map(|(base, rule)| {
                        rule.matched(path.strip_prefix(base).unwrap_or(&path), is_dir)
                    })
                    .find(|m| !m.is_none())
                    .is_some_and(|m| m.is_ignore())
            {
                continue;
            }
            if is_dir {
                if path.components().count() < 64 {
                    stack.push((path.clone(), rules.clone()));
                }
                if grep || !p.include_directories {
                    continue;
                }
            } else if (!include.is_empty() && !include.matched(rel, false).is_ignore())
                || (!p.file_extensions.is_empty()
                    && !p
                        .file_extensions
                        .iter()
                        .any(|s| name.ends_with(&format!(".{}", s.trim_start_matches('.')))))
            {
                continue;
            }
            if let Some(re) = &regex {
                if size > 1 << 20 {
                    continue;
                }
                let Some(left) = bytes.checked_sub(size) else {
                    truncated = true;
                    break 'walk;
                };
                bytes = left;
                let Some(text) = root.read_text(&path, 1 << 20) else {
                    continue;
                };
                for (i, line) in text.lines().enumerate() {
                    if line.len() > 8192 {
                        continue;
                    }
                    let mut spans = vec![];
                    let (mut prev, mut pos) = (0, 0);
                    for m in re.find_iter(line) {
                        if count == limit {
                            truncated = true;
                            break;
                        }
                        let start = pos + line[prev..m.start()].encode_utf16().count();
                        pos = start + m.as_str().encode_utf16().count();
                        prev = m.end();
                        spans.push(json!({"start":start,"end":pos}));
                        count += 1;
                    }
                    if !spans.is_empty() {
                        results.push(json!({"filePath":project.join(&path),"lineNumber":i+1,"content":line,"matches":spans}));
                    }
                    if truncated {
                        break 'walk;
                    }
                }
            } else {
                let mut key = rel.to_string_lossy().replace('\\', "/");
                if is_dir {
                    key.push('/');
                }
                if let Some((score, highlights)) = fuzzy(&key, &p.query) {
                    results.push(json!({"name":name,"path":key,"score":score,"highlights":highlights,"isDirectory":is_dir}));
                    if results.len() >= limit * 2 {
                        rank(&mut results, limit);
                    }
                }
            }
        }
    }
    if grep {
        return Ok(
            json!({"success":true,"contentMatches":results,"totalMatches":count,"shownMatches":count,"truncated":truncated}),
        );
    }
    rank(&mut results, limit);
    Ok(json!({"result":results,"truncated":truncated}))
}
fn rank(results: &mut Vec<Value>, limit: usize) {
    results.sort_by(|a, b| {
        b["score"]
            .as_i64()
            .cmp(&a["score"].as_i64())
            .then_with(|| a["path"].as_str().cmp(&b["path"].as_str()))
    });
    results.truncate(limit);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deck_search_limits_scope_and_indexes_utf16() {
        let temp = tempfile::tempdir().unwrap();
        let root = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
        root.create_dir("src").unwrap();
        root.write("src/test.py", "line\n🚀Hello hello").unwrap();
        root.write("src/.gitignore", "skip.py").unwrap();
        root.write("src/skip.py", "hello").unwrap();
        root.write("src/test.rs", "hello").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("test.py", temp.path().join("src/link.py")).unwrap();
        let mut req:Request=serde_json::from_value(json!({"projectDir":temp.path(),"action":"grepSearch","path":"","search":{"regex":"hello","ignoreCase":true,"glob":"*.py","limit":1}})).unwrap();
        let result = execute(&root, &req).unwrap();
        assert_eq!(result["contentMatches"][0]["lineNumber"], 2);
        assert_eq!(
            result["contentMatches"][0]["matches"],
            json!([{"start":2,"end":7}])
        );
        assert_eq!(result["truncated"], true);
        req.action = "searchFiles".into();
        req.search = Some(Params {
            query: "py".into(),
            ..Default::default()
        });
        let result = execute(&root, &req).unwrap();
        assert_eq!(result["result"].as_array().unwrap().len(), 1);
        assert_eq!(result["result"][0]["path"], "src/test.py");
        req.path = "../".into();
        assert!(execute(&root, &req).is_err());
    }
}
