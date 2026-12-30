//! meolli's agent tooling: what a Claude Code or Codex session needs to compose surfaces
//! with meolli's catalog, following the official A2UI agent SDK for the direct JSON format
//! (`docs/a2ui/agent.md`). It takes and returns values and does no I/O.

mod blocks;
mod catalog;
mod check;
mod discord;
mod format;
mod lenient_json;
mod prompt;
mod pyjson;
mod response;
mod skill;
mod text;

pub use blocks::{CLOSE_TAG, OPEN_TAG, RawPart, has_format_content, unwrap, wrap};
pub use catalog::{Transformer, provide, provide_document, transform};
pub use check::check_body;
pub use discord::{MANAGED_SKILL, discord_schema, discord_skill};
pub use format::DirectJsonFormat;
pub use prompt::prompt_snippet;
pub use response::{DirectJsonParser, DirectJsonPayload, ResponsePart, ResponseSyntax, decompile};
pub use skill::{
    ExportError, ExportPlan, Skill, SkillFiles, SkillSet, monolithic_skill, skill_set,
};

pub use text::{
    action_notice, conversation_copy, error_notice, from_room, local_error, mail_error,
    mail_refusal, person_message, web_input_notice, web_text,
};
