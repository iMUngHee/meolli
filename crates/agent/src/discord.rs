//! The catalog and skill used by sessions that compose Discord messages.

use meolli_a2ui::{A2uiError, Catalog};
use meolli_discord_render::{catalog, processor};
use serde_json::json;

use crate::{Skill, Transformer, prompt_snippet, transform};

/// Marks the skill file installed by meolli.
pub const MANAGED_SKILL: &str = "<!-- managed by meolli -->";

const INSTRUCTIONS: &str = r"
## Sending and receiving

- Run `meolli check` on the complete body first. Once you have a reply address, send it with
  `meolli send <address> [body]`. Use the address the person's pager message supplied.
- Text outside the A2UI blocks is posted as prose. Group a parent and newly referenced
  children in the same component update. Within one conversation, choose a unique
  surfaceId and reuse it for updates to that surface.
- Use one identifier for each component and reuse it in child references. For portable
  component IDs, use letters, digits and underscores, beginning with a letter or
  underscore (for example reviewButton). Use root as the Message component's ID.
- A line beginning `meolli action` introduces an `<a2ui-event>` block with the action name,
  surface, component and context. The optional `<a2ui-data-model>` block holds the
  surface's current data. A `meolli error` line describes a refused part or message.
  Read any event block for details, then correct the relevant part and resend.
- Pager previews show at most 280 characters of a body. Fetch the full message with
  `msg_list` or `pager ls`; act on each message ID once.
- Read FileUpload values through the modal action's context or set sendDataModel.
  Attachment URLs expire. Fetch an attachment promptly or ask the person to upload
  it again when the URL has expired.
";

/// The Discord catalog supported for agent composition.
///
/// # Errors
///
/// When the pruned catalog does not satisfy the core catalog rules.
pub fn discord_catalog() -> Result<Catalog, A2uiError> {
    let full = catalog();
    let supported = full
        .components()
        .keys()
        .filter(|name| name.as_str() != "File")
        .cloned()
        .collect();
    transform(&full, &[Transformer::Components(supported)])
}

/// The installed meolli skill, with an example checked through the real renderer.
///
/// # Errors
///
/// Propagates validation errors from the catalog, examples or generated skill.
pub fn discord_skill() -> Result<Skill, A2uiError> {
    let catalog = discord_catalog()?;
    let example = json!([{
        "version": "1.0",
        "createSurface": {"surfaceId": "review", "catalogId": catalog.id(), "components": [
            {"id": "root", "component": "Message", "children": ["summary", "controls"]},
            {"id": "summary", "component": "TextDisplay", "content": "The report is ready for review."},
            {"id": "controls", "component": "ActionRow", "children": ["ack"]},
            {"id": "ack", "component": "Button", "label": "Acknowledge", "action": {"event": {"name": "acknowledge"}}}
        ]}
    }]);
    processor()
        .process(&example)
        .map_err(|failure| failure.error)?;
    let snippet = prompt_snippet(&[catalog], &[example], None)?;
    Skill::new(
        "meolli",
        "Compose and send interactive surfaces to Discord through meolli.",
        &format!("{MANAGED_SKILL}\n\n{snippet}\n{INSTRUCTIONS}"),
        None,
    )
}
