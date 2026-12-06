//! meolli's agent tooling: what a Claude Code or Codex session needs to compose surfaces
//! with meolli's catalog, following the official A2UI agent SDK for the direct JSON format
//! (`docs/a2ui/agent.md`). It takes and returns values and does no I/O.

mod catalog;
mod prompt;
mod pyjson;
mod skill;

pub use catalog::{Transformer, provide, provide_document, transform};
pub use prompt::{CLOSE_TAG, OPEN_TAG, prompt_snippet};
pub use skill::{
    ExportError, ExportPlan, Skill, SkillFiles, SkillSet, monolithic_skill, skill_set,
};
