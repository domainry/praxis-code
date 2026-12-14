pub mod format;
pub mod graph;
pub mod languages;
pub mod parser;

use crate::agents::extension::PlatformExtensionContext;
use crate::agents::platform_extensions::PlatformExtension;
use crate::agents::tool_execution::ToolCallContext;
use anyhow::Result;
use async_trait::async_trait;
use ignore::WalkBuilder;
use indoc::indoc;
use oi_kit_agent::mcp::client::Error;
use parser::{FileAnalysis, Parser};
use rayon::prelude::*;
use rmcp::model::{
    CallToolResult, ContentBlock, Implementation, InitializeResult, JsonObject, ServerCapabilities,
    Tool, ToolAnnotations,
};
use schemars::{schema_for, JsonSchema};
use serde::Deserialize;
use serde_json::Value;
use std::path::{Path, PathBuf};
use tokio_util::sync::CancellationToken;

pub static EXTENSION_NAME: &str = "analyze";
const MAX_ANALYZE_FILE_BYTES: usize = 1024 * 1024;
const MAX_ANALYZE_FILES: usize = 4096;
const MAX_ANALYZE_DEPTH: u32 = 32;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AnalyzeParams {
    /// File or directory path to analyze
    pub path: String,
    /// Symbol name to focus on (triggers call graph mode)
    #[serde(default)]
    pub focus: Option<String>,
    /// Directory recursion depth limit (default 3, 0=unlimited). Also limits focus scan depth.
    #[serde(default = "default_max_depth")]
    pub max_depth: u32,
    /// Call graph traversal depth (default 2, 0=definitions only)
    #[serde(default = "default_follow_depth")]
    pub follow_depth: u32,
    /// Allow large outputs without size warning
    #[serde(default)]
    pub force: bool,
}

fn default_max_depth() -> u32 {
    3
}
fn default_follow_depth() -> u32 {
    2
}

pub struct AnalyzeClient {
    info: InitializeResult,
}

impl AnalyzeClient {
    pub fn new(_context: PlatformExtensionContext) -> Result<Self> {
        let info = InitializeResult::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(EXTENSION_NAME, "1.0.0").with_title("Analyze"))
            .with_instructions(indoc! {"
            Index code structure via tree-sitter. Use to navigate or summarize an unfamiliar
            and large codebase. Returns one of three views:

              1) Directory path → file tree with LOC, function, and class counts
                 (depth-limited).
              2) File path → list of functions (with signatures), classes, imports,
                 and call counts. Functions called >3x are marked •N.
              3) Any path + `focus` → incoming/outgoing call graph for a symbol
                 (case-sensitive).

            For large codebases, delegate analysis to a subagent and retain only the summary.
        "});

        Ok(Self { info })
    }

    fn schema<T: JsonSchema>() -> JsonObject {
        serde_json::to_value(schema_for!(T))
            .expect("schema serialization should succeed")
            .as_object()
            .expect("schema should serialize to an object")
            .clone()
    }

    fn parse_args<T: serde::de::DeserializeOwned>(
        arguments: Option<JsonObject>,
    ) -> Result<T, String> {
        let value = arguments
            .map(Value::Object)
            .ok_or_else(|| "Missing arguments".to_string())?;
        serde_json::from_value(value).map_err(|e| format!("Failed to parse arguments: {e}"))
    }

    fn resolve_workspace_path(
        path: &str,
        working_dir: Option<&Path>,
    ) -> Result<(PathBuf, PathBuf), String> {
        let working_dir =
            working_dir.ok_or_else(|| "working_dir is required for analyze".to_string())?;
        if Path::new(path).is_absolute() {
            return Err("Absolute paths are not allowed for analyze".to_string());
        }
        let base = working_dir
            .canonicalize()
            .map_err(|_| "Working directory is unavailable".to_string())?;
        let joined = base.join(path);
        if std::fs::symlink_metadata(&joined)
            .map(|metadata| metadata.file_type().is_symlink())
            .unwrap_or(false)
        {
            return Err("Symbolic-link paths cannot be analyzed".to_string());
        }
        let resolved = joined
            .canonicalize()
            .map_err(|_| "Analyze path was not found".to_string())?;
        if !resolved.starts_with(&base) {
            return Err("Analyze path escapes the working directory".to_string());
        }
        Ok((base, resolved))
    }

    fn analyze(&self, params: AnalyzeParams, base: &Path, path: PathBuf) -> CallToolResult {
        if !path.exists() {
            return CallToolResult::error(vec![ContentBlock::text(format!(
                "Error: path not found: {}",
                path.display()
            ))]);
        }

        if let Some(ref focus) = params.focus {
            self.focused_mode(
                base,
                &path,
                focus,
                params.follow_depth,
                params.max_depth,
                params.force,
            )
        } else if path.is_file() {
            self.semantic_mode(base, &path, params.force)
        } else {
            self.structure_mode(base, &path, params.max_depth, params.force)
        }
    }

    pub fn analyze_file(path: &Path) -> Option<FileAnalysis> {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        let file_name = path.file_name()?;
        let source = crate::skills::read_source_file_with_limit(
            parent,
            Path::new(file_name),
            MAX_ANALYZE_FILE_BYTES,
        )
        .ok()?;
        let parser = Parser::new();
        parser.analyze_file(path, &source)
    }

    fn analyze_file_confined(base: &Path, path: &Path) -> Option<FileAnalysis> {
        let relative = path.strip_prefix(base).ok()?;
        let source =
            crate::skills::read_source_file_with_limit(base, relative, MAX_ANALYZE_FILE_BYTES)
                .ok()?;
        crate::security::prompt_source::PromptSourcePolicy::inspect(Some(relative), &source)
            .ok()?;
        Parser::new().analyze_file(path, &source)
    }

    pub fn collect_files(dir: &Path, max_depth: u32) -> Vec<PathBuf> {
        let mut builder = WalkBuilder::new(dir);
        let max_depth = if max_depth == 0 {
            MAX_ANALYZE_DEPTH
        } else {
            max_depth.min(MAX_ANALYZE_DEPTH)
        };
        builder.max_depth(Some(max_depth as usize));
        builder
            .build()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_some_and(|ft| ft.is_file()))
            .map(|e| e.into_path())
            .take(MAX_ANALYZE_FILES)
            .collect()
    }

    fn structure_mode(
        &self,
        base: &Path,
        dir: &Path,
        max_depth: u32,
        force: bool,
    ) -> CallToolResult {
        let files = Self::collect_files(dir, max_depth);
        let total_files = files.len();

        let analyses: Vec<FileAnalysis> = files
            .par_iter()
            .filter_map(|f| Self::analyze_file_confined(base, f))
            .collect();

        let output = format::format_structure(&analyses, dir, max_depth, total_files);
        Self::finish(output, force)
    }

    fn semantic_mode(&self, base: &Path, path: &Path, force: bool) -> CallToolResult {
        match Self::analyze_file_confined(base, path) {
            Some(analysis) => {
                let root = path.parent().unwrap_or(path);
                let output = format::format_semantic(&analysis, root);
                Self::finish(output, force)
            }
            None => CallToolResult::error(vec![ContentBlock::text(format!(
                "Error: could not analyze {} (unsupported language or binary file)",
                path.display()
            ))]),
        }
    }

    fn focused_mode(
        &self,
        base: &Path,
        path: &Path,
        symbol: &str,
        follow_depth: u32,
        max_depth: u32,
        force: bool,
    ) -> CallToolResult {
        let files = if path.is_file() {
            vec![path.to_path_buf()]
        } else {
            Self::collect_files(path, max_depth)
        };

        let analyses: Vec<FileAnalysis> = files
            .par_iter()
            .filter_map(|f| Self::analyze_file_confined(base, f))
            .collect();

        let root = if path.is_file() {
            path.parent().unwrap_or(path)
        } else {
            path
        };
        let g = graph::CallGraph::build(&analyses);
        let output = format::format_focused(symbol, &g, follow_depth, analyses.len(), root);
        Self::finish(output, force)
    }

    fn finish(output: String, force: bool) -> CallToolResult {
        match format::check_size(&output, force) {
            Ok(text) => CallToolResult::success(vec![ContentBlock::text(text)]),
            Err(warning) => CallToolResult::error(vec![ContentBlock::text(warning)]),
        }
    }
}

#[async_trait]
impl PlatformExtension for AnalyzeClient {
    async fn list_tools(&self, _session_id: &str) -> Result<Vec<Tool>, Error> {
        let tool = Tool::new(
            "analyze".to_string(),
            "Analyze code structure in 3 modes: 1) Directory overview - file tree with LOC/function/class counts to max_depth. 2) File details - functions, classes, imports. 3) Symbol focus - call graphs across directory to max_depth (requires file or directory path, case-sensitive). Typical flow: directory → files → symbols. Functions called >3x show •N.".to_string(),
            Self::schema::<AnalyzeParams>(),
        )
        .annotate(ToolAnnotations::from_raw(
            Some("Analyze".to_string()),
            Some(true),
            Some(false),
            Some(true),
            Some(false),
        ));

        Ok(vec![tool])
    }

    async fn call_tool(
        &self,
        ctx: &ToolCallContext,
        name: &str,
        arguments: Option<JsonObject>,
        _cancellation_token: CancellationToken,
    ) -> Result<CallToolResult, Error> {
        let working_dir = ctx.working_dir.as_deref();
        match name {
            "analyze" => match Self::parse_args::<AnalyzeParams>(arguments) {
                Ok(params) => match Self::resolve_workspace_path(&params.path, working_dir) {
                    Ok((base, path)) => Ok(self.analyze(params, &base, path)),
                    Err(error) => Ok(CallToolResult::error(vec![ContentBlock::text(format!(
                        "Error: {error}"
                    ))])),
                },
                Err(error) => Ok(CallToolResult::error(vec![ContentBlock::text(format!(
                    "Error: {error}"
                ))])),
            },
            _ => Ok(CallToolResult::error(vec![ContentBlock::text(format!(
                "Error: Unknown tool: {name}"
            ))])),
        }
    }

    fn get_info(&self) -> Option<&InitializeResult> {
        Some(&self.info)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::SessionManager;
    use rmcp::model::ContentBlock;
    use std::fs;
    use std::sync::Arc;
    use tempfile::tempdir;

    fn ctx() -> PlatformExtensionContext {
        PlatformExtensionContext {
            providers: Default::default(),
            session_manager: Arc::new(SessionManager::new(std::env::temp_dir())),
            scheduler: None,
        }
    }

    fn text(result: &CallToolResult) -> &str {
        match &result.content[0] {
            ContentBlock::Text(t) => &t.text,
            _ => panic!("expected text"),
        }
    }

    #[tokio::test]
    async fn structure_mode() {
        let tmp = tempdir().unwrap();
        fs::write(
            tmp.path().join("lib.rs"),
            "use std::io;\nfn read() {}\nfn write() {}\nstruct Buffer;\n",
        )
        .unwrap();
        fs::write(
            tmp.path().join("app.py"),
            "import os\nclass App:\n    pass\ndef main():\n    pass\ndef run():\n    pass\n",
        )
        .unwrap();

        let client = AnalyzeClient::new(ctx()).unwrap();
        let result = client.analyze(
            AnalyzeParams {
                path: tmp.path().to_str().unwrap().into(),
                focus: None,
                max_depth: 3,
                follow_depth: 2,
                force: false,
            },
            tmp.path(),
            tmp.path().to_path_buf(),
        );
        let out = text(&result);

        assert!(out.contains("2 files"));
        assert!(out.contains("F"));
        assert!(out.contains("lib.rs"));
        assert!(out.contains("app.py"));
        assert!(out.contains("rust"));
        assert!(out.contains("python"));
    }

    #[tokio::test]
    async fn semantic_mode() {
        let tmp = tempdir().unwrap();
        let file = tmp.path().join("demo.rs");
        fs::write(
            &file,
            r#"
use std::collections::HashMap;
use std::io;

struct Config;

fn validate(x: i32) -> bool { x > 0 }
fn process() {
    validate(1);
    validate(2);
    validate(3);
    validate(4);
    helper();
}
fn helper() { validate(0); }
"#,
        )
        .unwrap();

        let client = AnalyzeClient::new(ctx()).unwrap();
        let result = client.analyze(
            AnalyzeParams {
                path: file.to_str().unwrap().into(),
                focus: None,
                max_depth: 3,
                follow_depth: 2,
                force: false,
            },
            tmp.path(),
            file.clone(),
        );
        let out = text(&result);

        // Functions listed with signatures and line numbers
        assert!(out.contains("F:"));
        assert!(out.contains("validate("));
        assert!(out.contains("process:"));
        assert!(out.contains("helper"));
        // Struct
        assert!(out.contains("C:"));
        assert!(out.contains("Config:"));
        // Imports
        assert!(out.contains("I:"));
        assert!(out.contains("std::collections::HashMap"));
        // validate called 5 times (>3) → •5
        assert!(out.contains("validate(") && out.contains("•5"));
    }

    #[tokio::test]
    async fn focused_mode() {
        let tmp = tempdir().unwrap();
        fs::write(tmp.path().join("a.rs"), "fn process() { validate(1); }\n").unwrap();
        fs::write(tmp.path().join("b.rs"), "fn validate() { process(); }\n").unwrap();

        let client = AnalyzeClient::new(ctx()).unwrap();
        let result = client.analyze(
            AnalyzeParams {
                path: tmp.path().to_str().unwrap().into(),
                focus: Some("process".into()),
                max_depth: 3,
                follow_depth: 2,
                force: false,
            },
            tmp.path(),
            tmp.path().to_path_buf(),
        );
        let out = text(&result);

        assert!(out.contains("FOCUS: process"));
        assert!(out.contains("DEF"));
        assert!(out.contains("IN") || out.contains("OUT"));
        assert!(out.contains("files analyzed"));
    }

    #[tokio::test]
    async fn error_and_edge() {
        let client = AnalyzeClient::new(ctx()).unwrap();

        // Nonexistent path
        let result = client.analyze(
            AnalyzeParams {
                path: "/no/such/path".into(),
                focus: None,
                max_depth: 3,
                follow_depth: 2,
                force: false,
            },
            Path::new("/"),
            PathBuf::from("/no/such/path"),
        );
        assert_eq!(result.is_error, Some(true));
        assert!(text(&result).contains("path not found"));

        // Empty directory → 0 files
        let tmp = tempdir().unwrap();
        let result = client.analyze(
            AnalyzeParams {
                path: tmp.path().to_str().unwrap().into(),
                focus: None,
                max_depth: 3,
                follow_depth: 2,
                force: false,
            },
            tmp.path(),
            tmp.path().to_path_buf(),
        );
        assert!(text(&result).contains("0 files"));

        // Size guard
        let big = "x".repeat(60_000);
        assert!(format::check_size(&big, false).is_err());
        assert!(format::check_size(&big, true).is_ok());
    }

    #[test]
    fn workspace_resolution_rejects_absolute_and_symbolic_link_paths() {
        let workspace = tempdir().unwrap();
        assert!(
            AnalyzeClient::resolve_workspace_path("/etc/passwd", Some(workspace.path())).is_err()
        );

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc/passwd", workspace.path().join("outside")).unwrap();
            assert!(
                AnalyzeClient::resolve_workspace_path("outside", Some(workspace.path())).is_err()
            );
        }
    }
}
