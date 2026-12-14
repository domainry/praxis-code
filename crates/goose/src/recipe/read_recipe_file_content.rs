use anyhow::{anyhow, Result};
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub struct RecipeFile {
    pub content: String,
    pub parent_dir: PathBuf,
    pub file_path: PathBuf,
}

pub fn read_recipe_file<P: AsRef<Path>>(recipe_path: P) -> Result<RecipeFile> {
    let raw_path = recipe_path.as_ref();
    let path = convert_path_with_tilde_expansion(raw_path);
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let parent_dir = parent.canonicalize().map_err(|e| {
        anyhow!(
            "Failed to resolve recipe directory {}: {}",
            parent.display(),
            e
        )
    })?;
    let file_name = path
        .file_name()
        .ok_or_else(|| anyhow!("Recipe path has no file name: {}", path.display()))?;
    let content = crate::skills::read_source_file(&parent_dir, Path::new(file_name))
        .map_err(|e| anyhow!("Failed to read recipe file {}: {}", path.display(), e))?;
    let file_path = parent_dir.join(file_name);
    crate::security::prompt_source::PromptSourcePolicy::inspect(Some(&file_path), &content)
        .map_err(|_| anyhow!("Recipe file is not safe to place in model context"))?;

    Ok(RecipeFile {
        content,
        parent_dir,
        file_path,
    })
}

fn convert_path_with_tilde_expansion(path: &Path) -> PathBuf {
    if let Some(path_str) = path.to_str() {
        // Handle exact "~" (Windows only to avoid changing behavior on Unix)
        if cfg!(windows) && path_str == "~" {
            if let Some(home_dir) = dirs::home_dir() {
                return home_dir;
            }
        }
        // Handle Unix-style "~/..."
        if let Some(stripped) = path_str.strip_prefix("~/") {
            if let Some(home_dir) = dirs::home_dir() {
                return home_dir.join(stripped);
            }
        }
        // Handle Windows-style "~\\..." (Windows only)
        #[cfg(windows)]
        if let Some(stripped) = path_str.strip_prefix("~\\") {
            if let Some(home_dir) = dirs::home_dir() {
                return home_dir.join(stripped);
            }
        }
    }
    PathBuf::from(path)
}

pub fn read_parameter_file_content<P: AsRef<Path>>(file_path: P) -> Result<String> {
    let raw_path = file_path.as_ref();
    let path = convert_path_with_tilde_expansion(raw_path);
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .canonicalize()
        .map_err(|_| anyhow!("Failed to resolve parameter file directory"))?;
    let file_name = path
        .file_name()
        .ok_or_else(|| anyhow!("Parameter file path has no file name"))?;
    let content = crate::skills::read_source_file(&parent, Path::new(file_name))
        .map_err(|_| anyhow!("Failed to read parameter file"))?;
    crate::security::prompt_source::PromptSourcePolicy::inspect(Some(&path), &content)
        .map_err(|_| anyhow!("Parameter file is not safe to place in model context"))?;

    Ok(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_read_parameter_file_content_success() {
        let temp_dir = TempDir::new().unwrap();
        let file_path = temp_dir.path().join("test_file.txt");
        let content = "Hello World\nSecond line\n    Third line";
        std::fs::write(&file_path, content).unwrap();

        let result = read_parameter_file_content(&file_path);
        assert!(result.is_ok());

        let expected = "Hello World\nSecond line\n    Third line";
        assert_eq!(result.unwrap(), expected);
    }

    #[test]
    fn test_read_parameter_file_content_nonexistent_file() {
        let missing_dir_result = read_parameter_file_content("/nonexistent/path/file.txt");
        assert!(missing_dir_result
            .unwrap_err()
            .to_string()
            .contains("Failed to resolve parameter file directory"));

        let temp_dir = TempDir::new().unwrap();
        let missing_file_result = read_parameter_file_content(temp_dir.path().join("missing.txt"));
        assert!(missing_file_result
            .unwrap_err()
            .to_string()
            .contains("Failed to read parameter file"));
    }

    #[test]
    fn read_parameter_file_rejects_sensitive_path_and_credentials() {
        let temp_dir = TempDir::new().unwrap();
        let env_file = temp_dir.path().join(".env.production");
        std::fs::write(&env_file, "API_TOKEN=production-token-value").unwrap();
        let note_file = temp_dir.path().join("note.txt");
        std::fs::write(
            &note_file,
            "OPENAI_API_KEY=sk-abcdefghijklmnopqrstuvwxyz012345",
        )
        .unwrap();

        assert!(read_parameter_file_content(env_file).is_err());
        assert!(read_parameter_file_content(note_file).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn read_parameter_file_rejects_links() {
        let temp_dir = TempDir::new().unwrap();
        let source = temp_dir.path().join("source.txt");
        std::fs::write(&source, "sensitive file contents").unwrap();
        let symbolic = temp_dir.path().join("symbolic.txt");
        std::os::unix::fs::symlink(&source, &symbolic).unwrap();
        let hard = temp_dir.path().join("hard.txt");
        std::fs::hard_link(&source, &hard).unwrap();

        assert!(read_parameter_file_content(symbolic).is_err());
        assert!(read_parameter_file_content(hard).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn read_recipe_file_rejects_symlink() {
        let temp_dir = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        let outside_recipe = outside.path().join("outside.yaml");
        std::fs::write(
            &outside_recipe,
            "title: Outside\ndescription: Outside\ninstructions: Untrusted",
        )
        .unwrap();
        let linked_recipe = temp_dir.path().join("linked.yaml");
        std::os::unix::fs::symlink(outside_recipe, &linked_recipe).unwrap();

        assert!(read_recipe_file(linked_recipe).is_err());
    }

    #[test]
    fn recipe_above_default_tool_response_threshold_is_allowed() {
        let temp_dir = TempDir::new().unwrap();
        let recipe_path = temp_dir.path().join("large.yaml");
        let content = "x".repeat(200_001);
        std::fs::write(&recipe_path, &content).unwrap();

        assert_eq!(read_recipe_file(recipe_path).unwrap().content, content);
    }
}
