//! meolli's agent tooling: what a Claude Code or Codex session needs to compose surfaces
//! with meolli's catalog, following the official A2UI agent SDK for the direct JSON format
//! (`docs/a2ui/agent.md`). It takes and returns values and does no I/O.

mod blocks;
mod catalog;
mod format;
mod lenient_json;
mod prompt;
mod pyjson;
mod response;
mod skill;

pub use blocks::{CLOSE_TAG, OPEN_TAG, RawPart, has_format_content, unwrap, wrap};
pub use catalog::{Transformer, provide, provide_document, transform};
pub use format::DirectJsonFormat;
pub use prompt::prompt_snippet;
pub use response::{DirectJsonParser, DirectJsonPayload, ResponsePart, ResponseSyntax, decompile};
pub use skill::{
    ExportError, ExportPlan, Skill, SkillFiles, SkillSet, monolithic_skill, skill_set,
};
