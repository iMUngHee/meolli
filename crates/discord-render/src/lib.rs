//! meolli's Discord catalog and renderer.
//!
//! Holds the Discord catalog document that agents compose surfaces from, the settings the
//! renderer runs the A2UI core with, the Discord check the core runs before commit, the
//! rendering of a resolved surface as a Discord message and its modals, and the handling
//! of clicks and modal submits on them. It does no I/O and knows nothing about how messages reach
//! Discord; the scope is in `docs/discord/catalog.md` and `docs/discord/renderer.md`.

mod check;
mod component;
mod files;
mod inbound;
mod interact;
mod render;
mod rules;
mod shown;
mod text;
mod web;

use std::sync::LazyLock;

use meolli_a2ui::{Catalog, CatalogOptions, ValidationConfig};

pub use check::{
    DiscordCheck, MAX_ACTION_BYTES, MAX_COMPONENTS, MAX_DATA_MODEL_BYTES, check_action,
    check_partial_components, check_partial_data, processor,
};
pub use files::{FileRef, MAX_FILES, show_uploads, shown_files};
pub use inbound::token;
pub use interact::{ControlEntry, Form, ModalEntry, Origin, Outbound, Response, click, submit};
pub use render::{
    Control, RenderContext, Rendered, RenderedModal, SendMarker, render_message, render_modal,
    retire,
};
pub use text::{render_plain_text, render_text_box, split_plain_text};
pub use web::{InputRefused, WebInput, WebView, web_view};

/// The catalog ID of meolli's Discord catalog.
pub const CATALOG_ID: &str = "urn:meolli:catalog:discord:v1";

/// The catalog document, `catalog/discord.json`.
const DOCUMENT: &str = include_str!("../catalog/discord.json");

/// meolli's Discord catalog, loaded with the core's catalog loader.
///
/// # Panics
///
/// Never in a build whose tests pass: the document is embedded, and the crate's tests load
/// it the same way.
#[must_use]
pub fn catalog() -> Catalog {
    static LOADED: LazyLock<Catalog> = LazyLock::new(|| {
        let document = serde_json::from_str(DOCUMENT).expect("the embedded catalog is valid JSON");
        Catalog::from_json(&document, &CatalogOptions::default())
            .expect("the embedded catalog loads with the core's loader")
    });
    LOADED.clone()
}

/// The validation settings the renderer runs the core with.
///
/// A surface may wait for its root and keep unreferenced components, but a reference to
/// a missing component and an unknown type or function are mistakes the agent must fix
/// (`docs/discord/renderer.md`, "Validation settings").
pub const VALIDATION: ValidationConfig = ValidationConfig {
    allow_orphan_components: true,
    allow_dangling_references: false,
    allow_missing_root: true,
    allow_unknown_elements: false,
    max_depth: None,
};

/// The node budget surfaces are resolved with before rendering
/// (`docs/discord/renderer.md`, "Size budgets").
pub const MAX_NODES: usize = 1000;
