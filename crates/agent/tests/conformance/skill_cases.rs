//! `export_to_directory`, `skill_set` and `monolithic_skill_equals_prompt_snippet`, as the
//! reference's `test_skill_conformance.py` runs them.

use std::path::{Path, PathBuf};

use meolli_a2ui::Catalog;
use meolli_agent::{
    Skill, SkillFiles, SkillSet, monolithic_skill, prompt_snippet, provide, skill_set,
};
use meolli_conformance::{Outcome, Repo, known_case_keys, known_keys};
use serde_json::Value;

use crate::support::expect_error;

/// `SkillFiles` over the real file system.
struct StdFiles;

impl SkillFiles for StdFiles {
    fn exists(&self, path: &Path) -> bool {
        std::fs::symlink_metadata(path).is_ok()
    }

    fn real_path(&self, path: &Path) -> std::io::Result<PathBuf> {
        std::fs::canonicalize(path)
    }

    fn remove(&mut self, path: &Path) -> std::io::Result<()> {
        if std::fs::symlink_metadata(path)?.is_dir() {
            std::fs::remove_dir_all(path)
        } else {
            std::fs::remove_file(path)
        }
    }

    fn create_dirs(&mut self, path: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(path)
    }

    fn write(&mut self, path: &Path, contents: &str) -> std::io::Result<()> {
        std::fs::write(path, contents)
    }
}

/// The catalogs of a skill case, relative to the checkout root, as the documents declare
/// their IDs and versions.
fn skill_catalogs(args: &Value, repo: &Repo) -> Result<Vec<Catalog>, String> {
    let paths: Vec<&str> = match (args.get("catalogs"), args.get("catalog")) {
        (Some(Value::Array(list)), _) => list.iter().filter_map(Value::as_str).collect(),
        (None, Some(Value::String(one))) => vec![one.as_str()],
        _ => Vec::new(),
    };
    paths
        .into_iter()
        .map(|path| {
            let text = std::fs::read_to_string(repo.path(path))
                .map_err(|e| format!("cannot read {path}: {e}"))?;
            provide(&text, None, None, &format!("'{path}'")).map_err(|e| format!("{path}: {e}"))
        })
        .collect()
}

pub fn export_to_directory(case: &Value, _: &Repo, name: &str) -> Outcome {
    known_case_keys(
        case,
        &[
            "action",
            "args",
            "expected_files",
            "expected_absent_files",
            "expect_error",
        ],
        name,
    )?;
    let args = &case["args"];
    known_keys(args, &["skills", "pre_existing_files"], "arg", name)?;
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("skill-export")
        .join(name.replace(['/', ':'], "_"));
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
    }
    for rel in args["pre_existing_files"].as_array().into_iter().flatten() {
        let path = dir.join(rel.as_str().ok_or("a file must be a string")?);
        std::fs::create_dir_all(path.parent().ok_or("no parent")?).map_err(|e| e.to_string())?;
        std::fs::write(&path, "pre-existing").map_err(|e| e.to_string())?;
    }
    let run = || -> Result<Vec<(String, String)>, meolli_a2ui::A2uiError> {
        let mut set = SkillSet::default();
        for spec in args["skills"].as_array().into_iter().flatten() {
            let text = |key: &str| spec.get(key).and_then(Value::as_str).unwrap_or_default();
            set.add(Skill::new(
                text("name"),
                text("description"),
                text("content"),
                spec.get("filename").and_then(Value::as_str),
            )?);
        }
        let plan = set.export_plan();
        plan.apply(&dir, &mut StdFiles).map_err(|e| {
            meolli_a2ui::A2uiError::new(meolli_a2ui::ErrorKind::Validation, e.to_string())
        })?;
        Ok(plan.files().to_vec())
    };
    match case.get("expect_error") {
        Some(spec) => expect_error(run().map(|_| ()), spec, name)?,
        None => {
            for (rel, markdown) in run().map_err(|e| format!("refused: {e}"))? {
                let written = std::fs::read_to_string(dir.join(&rel)).map_err(|e| e.to_string())?;
                if written != markdown {
                    return Err(format!("{rel} does not hold its skill's Markdown"));
                }
            }
        }
    }
    for rel in case["expected_files"].as_array().into_iter().flatten() {
        let rel = rel.as_str().unwrap_or_default();
        if !dir.join(rel).exists() {
            return Err(format!("expected {rel} to exist"));
        }
    }
    for rel in case["expected_absent_files"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let rel = rel.as_str().unwrap_or_default();
        if dir.join(rel).exists() {
            return Err(format!("expected {rel} to be removed"));
        }
    }
    Ok(())
}

pub fn skill_set_case(case: &Value, repo: &Repo, name: &str) -> Outcome {
    known_case_keys(case, &["action", "args", "expected_skills"], name)?;
    known_keys(
        &case["args"],
        &["format", "catalog", "catalogs"],
        "arg",
        name,
    )?;
    let catalogs = skill_catalogs(&case["args"], repo)?;
    let set = skill_set(&catalogs, &[]).map_err(|e| format!("refused: {e}"))?;
    let files: Vec<&str> = set.skills().iter().map(Skill::filename).collect();
    let expected: Vec<&str> = case["expected_skills"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if files != expected {
        return Err(format!("skills: expected {expected:?}, got {files:?}"));
    }
    Ok(())
}

pub fn monolithic(case: &Value, repo: &Repo, name: &str) -> Outcome {
    known_case_keys(case, &["action", "args"], name)?;
    known_keys(&case["args"], &["format", "catalogs"], "arg", name)?;
    let catalogs = skill_catalogs(&case["args"], repo)?;
    let skill = monolithic_skill(&catalogs, &[]).map_err(|e| format!("refused: {e}"))?;
    let snippet = prompt_snippet(&catalogs, &[], None).map_err(|e| format!("refused: {e}"))?;
    if skill.content() != format!("{snippet}\n") {
        return Err("the skill's content is not the snippet plus a newline".to_owned());
    }
    let markdown = skill.to_markdown();
    let body = markdown.split_once("---\n\n").map_or("", |(_, b)| b);
    if body != format!("{}\n", snippet.trim()) {
        return Err("the Markdown body is not the stripped snippet plus a newline".to_owned());
    }
    Ok(())
}
