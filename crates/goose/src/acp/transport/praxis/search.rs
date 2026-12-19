use super::*;
use crate::local_service::search::{self as matching, Entry, Params, Root};
use std::io;

struct Workspace(PathBuf);

impl Root for Workspace {
    fn entries_at(&self, path: &StdPath) -> io::Result<impl Iterator<Item = Entry>> {
        let directory = open_workspace_directory_handle(&self.0, path)?;
        let entries = read_workspace_directory_handle(&directory, &path.to_string_lossy())?;
        Ok(entries.into_iter().filter_map(|entry| {
            if entry.kind == WorkspaceFileKind::Symlink
                || entry.name.contains('\\')
                || entry.name.chars().any(char::is_control)
                || entry.path.len() > MAX_WORKSPACE_PATH_BYTES
            {
                return None;
            }
            Some(Entry {
                name: entry.name,
                directory: entry.kind == WorkspaceFileKind::Directory,
                size: entry.size_bytes,
            })
        }))
    }

    fn read_text(&self, path: &StdPath, limit: u64) -> Option<String> {
        let file = open_workspace_file_handle(&self.0, path).ok()?;
        let limit = limit.min(MAX_FILE_BYTES as u64);
        if file.metadata().ok()?.len() > limit {
            return None;
        }
        matching::read_limited(file, limit)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    grep: bool,
    params: Params,
}

pub(super) async fn run(
    workspace: PathBuf,
    requested: &str,
    encoded: &str,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let (scope, _) = normalize_workspace_path(requested)?;
    if scope
        .components()
        .any(|part| part.as_os_str().to_string_lossy().starts_with('.'))
    {
        return Err(workspace_resource_forbidden());
    }
    // Query values travel through the encrypted Relay envelope. URL-safe base64
    // keeps regex escapes and glob separators out of the URL path validator.
    if encoded.len() > 3072 {
        return Err(bad_request("Search parameters too long"));
    }
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| bad_request("Invalid search encoding"))?;
    let search: Search =
        serde_json::from_slice(&bytes).map_err(|_| bad_request("Invalid search parameters"))?;
    static READERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    let permit = READERS
        .try_acquire()
        .map_err(|_| (StatusCode::TOO_MANY_REQUESTS, "Search busy".into()))?;
    let result = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        // Never expose the host path to the client.
        matching::search(
            &Workspace(workspace),
            StdPath::new(""),
            &scope,
            search.grep,
            &search.params,
        )
    })
    .await
    .map_err(|_| internal_error("Workspace search failed"))?
    .map_err(io_error)?;
    Ok(Json(result))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::json;
    #[tokio::test]
    async fn workspace_search_filters_links_private_paths_and_ignored_files() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let dir = root.path().join("项目");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("test.rs"), "🚀Hello").unwrap();
        std::fs::write(dir.join(".gitignore"), "skip.rs").unwrap();
        std::fs::write(dir.join("skip.rs"), "Hello").unwrap();
        let secret = outside.path().join("secret.rs");
        std::fs::write(&secret, "Hello private").unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.join("link")).unwrap();
        std::fs::hard_link(&secret, dir.join("hard.rs")).unwrap();
        let encode = |value: serde_json::Value| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(value.to_string())
        };
        let content =
            encode(json!({"grep":true,"params":{"regex":"hello","ignoreCase":true,"glob":"*.rs"}}));
        let names = encode(json!({"grep":false,"params":{"query":"te.rs"}}));
        let result = run(root.path().into(), "项目", &content).await.unwrap().0;
        assert_eq!(result["totalMatches"], 1);
        assert_eq!(result["contentMatches"][0]["filePath"], "项目/test.rs");
        assert_eq!(result["contentMatches"][0]["matches"][0]["start"], 2);
        let result = run(root.path().into(), "项目", &names).await.unwrap().0;
        assert_eq!(result["result"][0]["path"], "test.rs");
        for path in ["../", ".praxis", "项目/link", "项目/.git"] {
            assert!(run(root.path().into(), path, &content).await.is_err());
        }
    }
}
