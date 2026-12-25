//! Skills (F-AGT-06): Markdown documents with YAML frontmatter that teach a Claude Code or
//! Codex session the catalog, as the reference SDK builds and exports them
//! (`skill/skill.py`, `skill/generator.py`).
//!
//! Exporting is a plan applied through [`SkillFiles`], which the caller implements over the
//! file system; the containment checks live here, the I/O does not.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use meolli_a2ui::{A2uiError, Catalog, ErrorKind};
use serde_json::Value;

use crate::prompt::{
    EXAMPLES_HEADING, base_rules, catalog_instructions, examples_text, prompt_snippet,
};

/// One skill: a name, a description, Markdown content and the file it is written to,
/// relative to the export directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    name: String,
    description: String,
    content: String,
    filename: String,
}

impl Skill {
    /// A skill written to `filename`, by default `<name>/SKILL.md`.
    ///
    /// # Errors
    ///
    /// A [`ErrorKind::Validation`] error when the filename is absolute or has an empty,
    /// `.` or `..` segment (either separator counts), so it could leave the export
    /// directory.
    pub fn new(
        name: &str,
        description: &str,
        content: &str,
        filename: Option<&str>,
    ) -> Result<Self, A2uiError> {
        let filename = filename.map_or_else(|| format!("{name}/SKILL.md"), str::to_owned);
        check_filename(&filename)?;
        Ok(Self {
            name: name.to_owned(),
            description: description.to_owned(),
            content: content.to_owned(),
            filename,
        })
    }

    /// The skill's name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The skill's content.
    #[must_use]
    pub fn content(&self) -> &str {
        &self.content
    }

    /// Where the skill is written, relative to the export directory.
    #[must_use]
    pub fn filename(&self) -> &str {
        &self.filename
    }

    /// The skill as a Markdown file: frontmatter with the name and the double-quoted
    /// description, a blank line, and the content without surrounding whitespace.
    #[must_use]
    pub fn to_markdown(&self) -> String {
        format!(
            "---\nname: {}\ndescription: {}\n---\n\n{}\n",
            yaml_quoted(&self.name),
            yaml_quoted(&self.description),
            self.content.trim()
        )
    }
}

fn check_filename(filename: &str) -> Result<(), A2uiError> {
    // An empty name or an absolute path has an empty segment, so the segment rule covers
    // them; a Windows drive is checked on its own.
    let windows_absolute = filename.len() >= 2 && filename.as_bytes()[1] == b':';
    let escapes = windows_absolute
        || filename
            .split(['/', '\\'])
            .any(|segment| matches!(segment, "" | "." | ".."));
    if escapes {
        return Err(A2uiError::new(
            ErrorKind::Validation,
            format!(
                "Skill filename '{filename}' must be a relative path without '.' or '..' segments."
            ),
        ));
    }
    Ok(())
}

/// A YAML double-quoted scalar as `PyYAML` writes one without `allow_unicode`: printable
/// ASCII kept, the short escapes, and `\x`, `\u` or `\U` escapes for everything else.
fn yaml_quoted(text: &str) -> String {
    let mut out = String::from('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\0' => out.push_str("\\0"),
            '\u{7}' => out.push_str("\\a"),
            '\u{8}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{b}' => out.push_str("\\v"),
            '\u{c}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            '\u{1b}' => out.push_str("\\e"),
            ' '..='~' => out.push(c),
            c if u32::from(c) <= 0xff => {
                let _ = write!(out, "\\x{:02X}", u32::from(c));
            }
            c if u32::from(c) <= 0xffff => {
                let _ = write!(out, "\\u{:04X}", u32::from(c));
            }
            c => {
                let _ = write!(out, "\\U{:08X}", u32::from(c));
            }
        }
    }
    out.push('"');
    out
}

/// Skills keyed by filename, in the order they were added; adding a skill with a filename
/// already present replaces it in place.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillSet {
    skills: Vec<Skill>,
}

impl SkillSet {
    /// Adds `skill`, replacing one with the same filename.
    pub fn add(&mut self, skill: Skill) {
        match self
            .skills
            .iter_mut()
            .find(|s| s.filename == skill.filename)
        {
            Some(existing) => *existing = skill,
            None => self.skills.push(skill),
        }
    }

    /// The skills in order.
    #[must_use]
    pub fn skills(&self) -> &[Skill] {
        &self.skills
    }

    /// What exporting the set writes and clears.
    #[must_use]
    pub fn export_plan(&self) -> ExportPlan {
        let mut clear: Vec<String> = Vec::new();
        for skill in &self.skills {
            if let Some((directory, _)) = skill.filename.rsplit_once(['/', '\\'])
                && !clear.iter().any(|d| d == directory)
            {
                clear.push(directory.to_owned());
            }
        }
        ExportPlan {
            clear,
            files: self
                .skills
                .iter()
                .map(|s| (s.filename.clone(), s.to_markdown()))
                .collect(),
        }
    }
}

/// The file operations an export needs, implemented by the caller over the file system.
pub trait SkillFiles {
    /// Whether anything (a file, directory or symlink) is at `path`, without following a
    /// final symlink.
    fn exists(&self, path: &Path) -> bool;
    /// `path` with every symlink resolved.
    ///
    /// # Errors
    ///
    /// When it cannot be resolved.
    fn real_path(&self, path: &Path) -> std::io::Result<PathBuf>;
    /// Removes what is at `path`: a file or symlink as such, a directory with its contents.
    ///
    /// # Errors
    ///
    /// When it cannot be removed.
    fn remove(&mut self, path: &Path) -> std::io::Result<()>;
    /// Creates `path` and its missing ancestors.
    ///
    /// # Errors
    ///
    /// When they cannot be created.
    fn create_dirs(&mut self, path: &Path) -> std::io::Result<()>;
    /// Writes `contents` to the file at `path`.
    ///
    /// # Errors
    ///
    /// When it cannot be written.
    fn write(&mut self, path: &Path, contents: &str) -> std::io::Result<()>;
}

/// Why an export stopped.
#[derive(Debug)]
pub enum ExportError {
    /// A skill directory's ancestor resolves outside the output directory; nothing was
    /// changed.
    Outside(String),
    /// A file operation failed.
    Io(std::io::Error),
}

impl std::fmt::Display for ExportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Outside(message) => f.write_str(message),
            Self::Io(e) => write!(f, "the skill export failed: {e}"),
        }
    }
}

impl std::error::Error for ExportError {}

impl From<std::io::Error> for ExportError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// What an export does: each skill's own directory is cleared (never the output directory
/// itself, never an ancestor), then every file is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportPlan {
    clear: Vec<String>,
    files: Vec<(String, String)>,
}

impl ExportPlan {
    /// The files to write: relative path and Markdown.
    #[must_use]
    pub fn files(&self) -> &[(String, String)] {
        &self.files
    }

    /// Runs the plan in `output` through `fs`. Before changing anything it resolves, for
    /// every directory to clear, the nearest existing ancestor from the directory's parent,
    /// and stops when one resolves outside the real output directory, as the reference's
    /// export does (`skill.py:281-309`).
    ///
    /// # Errors
    ///
    /// [`ExportError::Outside`] with nothing changed, or [`ExportError::Io`].
    pub fn apply(&self, output: &Path, fs: &mut impl SkillFiles) -> Result<(), ExportError> {
        fs.create_dirs(output)?;
        let root = fs.real_path(output)?;
        for directory in &self.clear {
            let target = output.join(directory);
            let mut existing = target.parent().unwrap_or(output).to_path_buf();
            while !fs.exists(&existing) {
                match existing.parent() {
                    Some(parent) if parent != existing => existing = parent.to_path_buf(),
                    _ => break,
                }
            }
            let real = fs.real_path(&existing)?;
            if !real.starts_with(&root) {
                return Err(ExportError::Outside(format!(
                    "Skill directory '{directory}' resolves through a symlink to '{}', outside the output directory.",
                    real.display()
                )));
            }
        }
        for directory in &self.clear {
            let target = output.join(directory);
            if fs.exists(&target) {
                fs.remove(&target)?;
            }
        }
        for (filename, markdown) in &self.files {
            let path = output.join(filename);
            if let Some(parent) = path.parent() {
                fs.create_dirs(parent)?;
            }
            fs.write(&path, markdown)?;
        }
        Ok(())
    }
}

/// The monolithic skill of the direct JSON format: the prompt snippet plus a newline.
///
/// # Errors
///
/// As [`prompt_snippet`].
pub fn monolithic_skill(catalogs: &[Catalog], examples: &[Value]) -> Result<Skill, A2uiError> {
    let content = prompt_snippet(catalogs, examples, None)? + "\n";
    Skill::new(
        "a2ui",
        "Generates interactive user interface components for user requests.",
        &content,
        None,
    )
}

/// The skill set of the direct JSON format.
///
/// It holds `a2ui-core` with the rules and protocol schemas, then one skill per catalog
/// with its schema block; the examples go to the first catalog's skill, as the reference
/// adds each set of examples once.
///
/// # Errors
///
/// As [`prompt_snippet`].
pub fn skill_set(catalogs: &[Catalog], examples: &[Value]) -> Result<SkillSet, A2uiError> {
    let mut set = SkillSet::default();
    set.add(Skill::new(
        "a2ui-core",
        "Core A2UI protocol instructions and syntax rules for UI generation.",
        &(base_rules(catalogs, None)?.trim().to_owned() + "\n"),
        None,
    )?);
    let examples = examples_text(catalogs, examples)?;
    for (i, catalog) in catalogs.iter().enumerate() {
        let name = clean_name(catalog.id());
        let mut body = catalog_instructions(std::slice::from_ref(catalog));
        if i == 0 && !examples.is_empty() {
            body = format!("{body}\n\n{EXAMPLES_HEADING}{examples}");
        }
        set.add(Skill::new(
            &format!("a2ui-{name}"),
            &format!("UI component catalog signatures for {name}. Use when building {name} user interface components."),
            &(body.trim().to_owned() + "\n"),
            None,
        )?);
    }
    Ok(set)
}

/// A short name for a catalog ID (`_clean_catalog_name`): the last path segment that is
/// not a `.json` file or, when that is a version such as `v1`, the one before it.
fn clean_name(catalog_id: &str) -> String {
    if catalog_id.is_empty() {
        return "basic".to_owned();
    }
    let id = catalog_id.replace('\\', "/");
    if !id.contains('/') {
        return id.to_lowercase();
    }
    #[expect(
        clippy::case_sensitive_file_extension_comparisons,
        reason = "the reference's `_clean_catalog_name` compares `.json` case-sensitively"
    )]
    let parts: Vec<&str> = id
        .split('/')
        .filter(|p| !p.is_empty() && !p.ends_with(".json"))
        .collect();
    let is_version = |segment: &str| {
        segment.strip_prefix('v').is_some_and(|rest| {
            !rest.is_empty()
                && rest
                    .split(['.', '_'])
                    .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
    };
    let candidate = match parts.as_slice() {
        [] => id.as_str(),
        [.., before, last] if is_version(last) => before,
        [.., last] => last,
    };
    candidate.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filenames_must_stay_inside_the_export_directory() {
        for bad in [
            "",
            "/abs/SKILL.md",
            "\\abs",
            "C:/x",
            "../out/SKILL.md",
            "a//b",
            "a/./b",
            "a\\..\\b",
        ] {
            Skill::new("n", "d", "c", Some(bad)).unwrap_err();
        }
        assert_eq!(
            Skill::new("n", "d", "c", None).unwrap().filename(),
            "n/SKILL.md"
        );
        Skill::new("n", "d", "c", Some("src/skills/n/SKILL.md")).unwrap();
    }

    #[test]
    fn markdown_quotes_like_pyyaml() {
        let skill = Skill::new("a2ui-core", "Says \"hi\"\tand é", "\n# Core\n\n", None).unwrap();
        assert_eq!(
            skill.to_markdown(),
            "---\nname: \"a2ui-core\"\ndescription: \"Says \\\"hi\\\"\\tand \\xE9\"\n---\n\n# Core\n"
        );
    }

    /// A file system of paths, where `links` map a directory to where it really is.
    #[derive(Default)]
    struct FakeFiles {
        present: std::collections::BTreeSet<PathBuf>,
        links: std::collections::BTreeMap<PathBuf, PathBuf>,
        changes: Vec<String>,
    }

    /// A path as these tests write it, also where the separator is a backslash.
    fn shown(path: &Path) -> String {
        path.display().to_string().replace('\\', "/")
    }

    impl SkillFiles for FakeFiles {
        fn exists(&self, path: &Path) -> bool {
            self.present.contains(path) || self.links.contains_key(path)
        }

        fn real_path(&self, path: &Path) -> std::io::Result<PathBuf> {
            for (link, target) in &self.links {
                if let Ok(rest) = path.strip_prefix(link) {
                    return Ok(target.join(rest));
                }
            }
            if self.present.contains(path) {
                Ok(path.to_path_buf())
            } else {
                Err(std::io::Error::from(std::io::ErrorKind::NotFound))
            }
        }

        fn remove(&mut self, path: &Path) -> std::io::Result<()> {
            self.changes.push(format!("remove {}", shown(path)));
            self.links.remove(path);
            self.present.remove(path);
            Ok(())
        }

        fn create_dirs(&mut self, path: &Path) -> std::io::Result<()> {
            if path != Path::new("/out") {
                self.changes.push(format!("mkdir {}", shown(path)));
            }
            self.present.insert(path.to_path_buf());
            Ok(())
        }

        fn write(&mut self, path: &Path, _: &str) -> std::io::Result<()> {
            self.changes.push(format!("write {}", shown(path)));
            self.present.insert(path.to_path_buf());
            Ok(())
        }
    }

    fn one_skill(filename: &str) -> SkillSet {
        let mut set = SkillSet::default();
        set.add(Skill::new("n", "d", "c", Some(filename)).unwrap());
        set
    }

    #[test]
    fn an_ancestor_outside_the_output_directory_stops_the_export_unchanged() {
        let mut fs = FakeFiles::default();
        fs.present.insert(PathBuf::from("/out"));
        fs.links
            .insert(PathBuf::from("/out/src"), PathBuf::from("/elsewhere/src"));
        let error = one_skill("src/skills/n/SKILL.md")
            .export_plan()
            .apply(Path::new("/out"), &mut fs)
            .unwrap_err();
        assert!(matches!(error, ExportError::Outside(_)), "{error}");
        assert_eq!(fs.changes, Vec::<String>::new());
    }

    #[test]
    fn a_symlinked_skill_directory_is_replaced() {
        let mut fs = FakeFiles::default();
        fs.present.insert(PathBuf::from("/out"));
        fs.links
            .insert(PathBuf::from("/out/n"), PathBuf::from("/elsewhere/n"));
        one_skill("n/SKILL.md")
            .export_plan()
            .apply(Path::new("/out"), &mut fs)
            .unwrap();
        assert_eq!(
            fs.changes,
            ["remove /out/n", "mkdir /out/n", "write /out/n/SKILL.md"]
        );
        assert!(!fs.links.contains_key(Path::new("/out/n")));
    }

    #[test]
    fn a_new_nested_skill_directory_is_checked_at_its_nearest_existing_ancestor() {
        let mut fs = FakeFiles::default();
        fs.present.insert(PathBuf::from("/out"));
        let mut set = one_skill("a/b/n/SKILL.md");
        set.add(Skill::new("m", "d", "c", Some("a/b/n/OTHER.md")).unwrap());
        let plan = set.export_plan();
        assert_eq!(plan.clear, ["a/b/n"]);
        assert_eq!(plan.files().len(), 2);
        plan.apply(Path::new("/out"), &mut fs).unwrap();
        assert_eq!(fs.changes[0], "mkdir /out/a/b/n");
    }

    #[test]
    fn skills_know_their_name_and_errors_explain_themselves() {
        assert_eq!(Skill::new("core", "d", "c", None).unwrap().name(), "core");
        assert_eq!(
            ExportError::Outside("outside".into()).to_string(),
            "outside"
        );
        let io = ExportError::from(std::io::Error::from(std::io::ErrorKind::NotFound));
        assert!(
            io.to_string().starts_with("the skill export failed"),
            "{io}"
        );
    }

    #[test]
    fn yaml_escapes_follow_the_code_point() {
        assert_eq!(
            yaml_quoted("\u{1}é\u{100}😀"),
            "\"\\x01\\xE9\\u0100\\U0001F600\""
        );
    }

    #[test]
    fn examples_go_to_the_first_catalog_skill_only() {
        let load = |id: &str| {
            crate::provide_document(
                &serde_json::json!({"catalogId": id, "protocolVersion": "1.0", "components": {
                    "Text": {"type": "object", "properties": {"component": {"const": "Text"}, "text": {"type": "string"}}, "required": ["component", "text"]}
                }}),
                None,
                None,
                id,
            )
            .unwrap()
        };
        let catalogs = [load("x/one"), load("x/two")];
        let example = serde_json::json!([
            {"version": "1.0", "createSurface": {"surfaceId": "s", "catalogId": "x/one"}},
            {"version": "1.0", "updateComponents": {"surfaceId": "s", "components": [{"id": "root", "component": "Text", "text": "hi"}]}}
        ]);
        let with = skill_set(&catalogs, std::slice::from_ref(&example)).unwrap();
        let has_examples: Vec<bool> = with
            .skills()
            .iter()
            .map(|s| s.content().contains("### Examples:"))
            .collect();
        assert_eq!(has_examples, [false, true, false]);
        let without = skill_set(&catalogs, &[]).unwrap();
        assert!(
            without
                .skills()
                .iter()
                .all(|s| !s.content().contains("### Examples:"))
        );
    }

    #[test]
    fn catalog_names_skip_versions_and_files() {
        assert_eq!(
            clean_name("https://a2ui.org/specification/v1_0/catalogs/basic/v1/catalog.json"),
            "basic"
        );
        assert_eq!(
            clean_name("urn:meolli:catalog:discord:v1"),
            "urn:meolli:catalog:discord:v1"
        );
        assert_eq!(clean_name("conformance/Simplified"), "simplified");
        assert_eq!(clean_name(""), "basic");
        assert_eq!(clean_name("x/v"), "v");
        assert_eq!(clean_name("x/v1_"), "v1_");
        assert_eq!(clean_name("x/vx"), "vx");
        assert_eq!(clean_name("x/v1_2"), "x");
    }
}
