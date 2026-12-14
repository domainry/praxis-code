//! Application-independent skill argument substitution, rendering and the skill operation.
//! Native targets also support filesystem discovery under explicit roots.

mod arguments;
#[cfg(not(target_arch = "wasm32"))]
mod discovery;
mod operation;

#[cfg(not(target_arch = "wasm32"))]
pub use discovery::{discover_skills, SkillRoot};
pub use operation::{SkillOperation, SkillSource, LOAD_SKILL_TOOL_NAME};

use anyhow::Result;
use arguments::apply_skill_arguments;
use goose_acp_types::custom_requests::SourceEntry;
use std::path::Path;

fn skill_argument_names(skill: &SourceEntry) -> Vec<String> {
    skill
        .properties
        .get("arguments")
        .and_then(|value| value.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str())
                .filter(|name| !name.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Returns skill content with optional argument substitution.
pub fn skill_content_with_args(skill: &SourceEntry, args: Option<&str>) -> Result<String> {
    let content = if let Some(args) = args {
        apply_skill_arguments(&skill.content, args, &skill_argument_names(skill))?
    } else {
        skill.content.clone()
    };

    Ok(content)
}

/// Formats a loaded skill using caller-supplied, postprocessed content.
pub fn loaded_skill_context(skill: &SourceEntry, content: &str) -> String {
    let title = format!("{} ({})", skill.name, skill.source_type);
    let mut output = format!(
        "# Loaded Skill: {title}\n\n{}\n\n## Content\n\n{}\n",
        skill.description, content
    );

    if !skill.supporting_files.is_empty() {
        let skill_dir = Path::new(&skill.path);
        output.push_str(
            "\n## Supporting Files\n\nLoad a listed file through `load_skill`; host filesystem paths are intentionally not exposed to model context.\n\n",
        );
        for file in &skill.supporting_files {
            if let Ok(relative) = Path::new(file).strip_prefix(skill_dir) {
                let rel_str = relative.to_string_lossy().replace('\\', "/");
                output.push_str(&format!(
                    "- {} (load_skill(name: \"{}/{}\"))\n",
                    rel_str, skill.name, rel_str
                ));
            }
        }
    }

    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use goose_acp_types::custom_requests::SourceType;
    use std::collections::HashMap;

    #[test]
    fn loaded_skill_context_does_not_expose_host_paths() {
        let root = Path::new("/private/user-home/.agents/skills/reviewer");
        let skill = SourceEntry {
            source_type: SourceType::Skill,
            name: "reviewer".to_string(),
            description: "Reviews code".to_string(),
            content: "Review carefully".to_string(),
            path: root.to_string_lossy().into_owned(),
            global: true,
            writable: true,
            supporting_files: vec![root.join("guide.md").to_string_lossy().into_owned()],
            properties: HashMap::new(),
        };

        let context = loaded_skill_context(&skill, &skill.content);

        assert!(context.contains("reviewer/guide.md"));
        assert!(!context.contains("/private/user-home"));
    }
}
