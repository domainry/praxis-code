//! Native filesystem skill discovery under caller-supplied roots.

use goose_acp_types::custom_requests::{SourceEntry, SourceType};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use tracing::warn;

const MAX_SKILL_FILE_BYTES: usize = 1024 * 1024;
const MAX_DISCOVERY_ENTRIES: usize = 4096;
const MAX_DISCOVERY_DEPTH: usize = 16;
const MAX_SUPPORTING_FILES: usize = 128;
const MAX_SUPPORTING_RELATIVE_PATH_CHARACTERS: usize = 256;
const MAX_SKILL_DESCRIPTION_CHARACTERS: usize = 512;

/// A host-selected search root; earlier roots take precedence.
#[derive(Debug, Clone)]
pub struct SkillRoot {
    /// Directory searched recursively for `SKILL.md`. Returned entry paths identify
    /// the containing skill directory, not the Markdown file.
    /// Relative roots are resolved against the process working directory.
    pub path: PathBuf,
    /// Scope metadata copied to each entry, not inferred from its location.
    pub global: bool,
    /// Writability metadata copied to each entry. Discovery does not check
    /// permissions or enforce whether a host may modify the skill.
    pub writable: bool,
    /// Retain lexical skill-directory and supporting-file paths (e.g. an explicitly
    /// configured plugin-root link) instead of returning their canonical spelling.
    /// Discovery never follows links below the selected root.
    pub preserve_path: bool,
}

#[derive(Debug, Deserialize)]
struct Frontmatter {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: String,
    #[serde(default)]
    metadata: HashMap<String, Value>,
}

fn parse_frontmatter<T: for<'de> Deserialize<'de>>(
    content: &str,
) -> Result<Option<(T, String)>, serde_yaml::Error> {
    let parts: Vec<&str> = content.split("---").collect();
    if parts.len() < 3 {
        return Ok(None);
    }

    let yaml_content = parts[1].trim();
    let metadata: T = serde_yaml::from_str(yaml_content)?;

    let body = parts[2..].join("---").trim().to_string();
    Ok(Some((metadata, body)))
}

fn parse_skill_content(
    content: &str,
    path: &Path,
    global: bool,
    writable: bool,
) -> Option<SourceEntry> {
    let (metadata, body): (Frontmatter, String) = match parse_frontmatter(content) {
        Ok(Some(parsed)) => parsed,
        Ok(None) => return None,
        Err(e) => {
            warn!("Failed to parse skill frontmatter: {}", e);
            return None;
        }
    };

    let name = match metadata.name.filter(|n| !n.is_empty()) {
        Some(n) => n,
        None => {
            warn!(
                "Skill at '{}' is missing a required 'name' in frontmatter, skipping",
                path.display()
            );
            return None;
        }
    };

    if name.len() > 64 || !is_valid_skill_name(&name) {
        warn!("Skill name is invalid; skipping");
        return None;
    }
    if metadata.description.chars().count() > MAX_SKILL_DESCRIPTION_CHARACTERS
        || metadata.description.contains('\r')
        || metadata.description.contains('\n')
    {
        warn!("Skill description is invalid; skipping");
        return None;
    }

    Some(SourceEntry {
        source_type: SourceType::Skill,
        name,
        description: metadata.description,
        content: body,
        path: path.to_string_lossy().into_owned(),
        global,
        writable,
        supporting_files: Vec::new(),
        properties: metadata.metadata,
    })
}

fn is_valid_skill_name(name: &str) -> bool {
    let valid_slug = |value: &str| {
        !value.is_empty()
            && !value.starts_with('-')
            && !value.ends_with('-')
            && !value.contains("--")
            && value.chars().all(|character| {
                character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-'
            })
    };

    let mut parts = name.split(':');
    let first = parts.next().unwrap_or_default();
    let Some(second) = parts.next() else {
        return valid_slug(first);
    };
    if parts.next().is_some() || !valid_slug(second) {
        return false;
    }
    !first.is_empty()
        && !first.starts_with(['-', '.'])
        && !first.ends_with(['-', '.'])
        && !first.contains("--")
        && !first.contains("..")
        && first.chars().all(|character| {
            character.is_ascii_lowercase()
                || character.is_ascii_digit()
                || matches!(character, '-' | '.')
        })
}

fn should_skip_dir(path: &Path) -> bool {
    matches!(
        path.file_name().and_then(|name| name.to_str()),
        Some(".git") | Some(".hg") | Some(".svn")
    )
}

struct DiscoveryBudget {
    remaining_entries: usize,
}

fn walk_files_recursively<F, G>(
    dir: &Path,
    depth: usize,
    budget: &mut DiscoveryBudget,
    should_descend: &mut G,
    visit_file: &mut F,
) where
    F: FnMut(&Path),
    G: FnMut(&Path) -> bool,
{
    if depth > MAX_DISCOVERY_DEPTH || budget.remaining_entries == 0 {
        return;
    }
    let mut entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries.flatten().collect::<Vec<_>>(),
        Err(_) => return,
    };
    entries.sort_by_key(|entry| entry.file_name());

    for entry in entries {
        if budget.remaining_entries == 0 {
            break;
        }
        budget.remaining_entries -= 1;
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            if depth < MAX_DISCOVERY_DEPTH && should_descend(&path) {
                walk_files_recursively(&path, depth + 1, budget, should_descend, visit_file);
            }
        } else if file_type.is_file() {
            visit_file(&path);
        }
    }
}

fn read_regular_utf8_with_limit(path: &Path, max_bytes: usize) -> io::Result<String> {
    let listed_metadata = std::fs::symlink_metadata(path)?;
    if !listed_metadata.file_type().is_file() || listed_metadata.len() > max_bytes as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "skill source is not a bounded regular file",
        ));
    }

    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_CLOEXEC | libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    let opened_metadata = file.metadata()?;
    if !opened_metadata.is_file() || opened_metadata.len() > max_bytes as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "skill source is not a bounded regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if opened_metadata.nlink() != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "skill source must have exactly one hard link",
            ));
        }
    }

    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "skill source exceeds its size limit",
        ));
    }
    String::from_utf8(bytes).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn scan_skills_from_dir(
    dir: &Path,
    global: bool,
    writable: bool,
    preserve_path: bool,
    seen: &mut HashSet<String>,
) -> Vec<SourceEntry> {
    let canonical_root = match dir.canonicalize() {
        Ok(root) if root.is_dir() => root,
        _ => return Vec::new(),
    };
    let mut skill_files = Vec::new();
    let mut discovery_budget = DiscoveryBudget {
        remaining_entries: MAX_DISCOVERY_ENTRIES,
    };

    walk_files_recursively(
        &canonical_root,
        0,
        &mut discovery_budget,
        &mut |path| !should_skip_dir(path),
        &mut |path| {
            if path.file_name().and_then(|name| name.to_str()) == Some("SKILL.md") {
                skill_files.push(path.to_path_buf());
            }
        },
    );

    let mut sources = Vec::new();
    for skill_file in skill_files {
        let Some(skill_dir) = skill_file.parent() else {
            continue;
        };
        let relative_skill_dir = match skill_dir.strip_prefix(&canonical_root) {
            Ok(relative) => relative,
            Err(_) => continue,
        };
        let registered_skill_dir = if preserve_path {
            dir.join(relative_skill_dir)
        } else {
            skill_dir.to_path_buf()
        };
        let content = match read_regular_utf8_with_limit(&skill_file, MAX_SKILL_FILE_BYTES) {
            Ok(c) => c,
            Err(_) => {
                warn!("Failed to read skill source");
                continue;
            }
        };

        if let Some(mut source) =
            parse_skill_content(&content, &registered_skill_dir, global, writable)
        {
            if !seen.contains(&source.name) {
                let mut files = Vec::new();
                let mut support_budget = DiscoveryBudget {
                    remaining_entries: MAX_DISCOVERY_ENTRIES,
                };
                walk_files_recursively(
                    skill_dir,
                    0,
                    &mut support_budget,
                    &mut |path| !should_skip_dir(path) && !path.join("SKILL.md").is_file(),
                    &mut |path| {
                        if files.len() < MAX_SUPPORTING_FILES
                            && path.file_name().and_then(|n| n.to_str()) != Some("SKILL.md")
                        {
                            if let Ok(relative) = path.strip_prefix(skill_dir) {
                                if relative.to_string_lossy().chars().count()
                                    > MAX_SUPPORTING_RELATIVE_PATH_CHARACTERS
                                {
                                    return;
                                }
                                files.push(
                                    registered_skill_dir
                                        .join(relative)
                                        .to_string_lossy()
                                        .into_owned(),
                                );
                            }
                        }
                    },
                );
                source.supporting_files = files;

                seen.insert(source.name.clone());
                sources.push(source);
            }
        }
    }
    sources
}

/// Recursively discovers skills from explicit roots, without consulting host configuration.
///
/// Roots are visited in input order. The first successfully parsed entry with a
/// given name wins; names are compared exactly and case-sensitively. Traversal
/// within each root is unsorted, so result order, duplicate-name winners within a
/// root, and supporting-file order are unspecified.
///
/// Discovery is best-effort: missing or unreadable directories and invalid or
/// unreadable skills are skipped. Some failures emit tracing warnings; no errors
/// are returned. An empty result does not distinguish no skills from a failed scan.
///
/// The selected root is canonicalized once as an explicit capability. Entries
/// below it are bounded and links are skipped. Hosts that place skill content in
/// a model context should still reopen `SKILL.md` through their own confined
/// reader immediately before use.
pub fn discover_skills(roots: impl IntoIterator<Item = SkillRoot>) -> Vec<SourceEntry> {
    let mut sources: Vec<SourceEntry> = Vec::new();
    let mut seen = HashSet::new();

    for dir in roots {
        for source in scan_skills_from_dir(
            &dir.path,
            dir.global,
            dir.writable,
            dir.preserve_path,
            &mut seen,
        ) {
            sources.push(source);
        }
    }

    sources
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skill_names_allow_protocol_namespaces_but_reject_ambiguous_forms() {
        assert!(is_valid_skill_name("review-code"));
        assert!(is_valid_skill_name("acme.tools:review-code"));
        for name in [
            "acme::review",
            "acme:Review",
            ".acme:review",
            "acme..tools:review",
        ] {
            assert!(!is_valid_skill_name(name), "{name}");
        }
    }

    fn root(path: &Path) -> SkillRoot {
        SkillRoot {
            path: path.to_path_buf(),
            global: false,
            writable: true,
            preserve_path: false,
        }
    }

    fn write_skill(path: &Path, name: &str, body: &str) {
        std::fs::create_dir_all(path).unwrap();
        std::fs::write(
            path.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: Test\n---\n{body}"),
        )
        .unwrap();
    }

    #[test]
    fn discovers_bounded_regular_skill_and_supporting_file() {
        let directory = tempfile::tempdir().unwrap();
        let skill = directory.path().join("safe");
        write_skill(&skill, "safe", "Safe instructions");
        std::fs::write(skill.join("guide.md"), "Guide").unwrap();

        let sources = discover_skills([root(directory.path())]);

        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].name, "safe");
        assert_eq!(sources[0].supporting_files.len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn does_not_follow_skill_or_supporting_file_links() {
        let directory = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        write_skill(outside.path(), "outside", "OUTSIDE_SKILL_SENTINEL");
        std::os::unix::fs::symlink(outside.path(), directory.path().join("linked-skill")).unwrap();
        let safe = directory.path().join("safe");
        write_skill(&safe, "safe", "Safe instructions");
        std::os::unix::fs::symlink(
            outside.path().join("SKILL.md"),
            safe.join("linked-guide.md"),
        )
        .unwrap();

        let sources = discover_skills([root(directory.path())]);

        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].name, "safe");
        assert!(sources[0].supporting_files.is_empty());
        assert!(!sources[0].content.contains("OUTSIDE_SKILL_SENTINEL"));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_hard_linked_skill_source() {
        let directory = tempfile::tempdir().unwrap();
        let skill = directory.path().join("linked");
        std::fs::create_dir(&skill).unwrap();
        let source = directory.path().join("private.md");
        std::fs::write(
            &source,
            "---\nname: linked\ndescription: Test\n---\nHARD_LINK_SENTINEL",
        )
        .unwrap();
        std::fs::hard_link(source, skill.join("SKILL.md")).unwrap();

        assert!(discover_skills([root(directory.path())]).is_empty());
    }

    #[test]
    fn rejects_oversized_skill_source() {
        let directory = tempfile::tempdir().unwrap();
        let skill = directory.path().join("large");
        std::fs::create_dir(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), vec![b'x'; MAX_SKILL_FILE_BYTES + 1]).unwrap();

        assert!(discover_skills([root(directory.path())]).is_empty());
    }
}
