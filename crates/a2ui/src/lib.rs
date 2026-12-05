//! A2UI v1.0 core for meolli.
//!
//! Owns message parsing and validation, surfaces and their data models, and resolution of a
//! surface into a tree. It knows nothing about Discord or about how messages travel; the
//! scope is in `docs/a2ui/core.md`.

mod catalog;
mod data_model;
mod error;
mod identifier;
mod pointer;
mod schema;

pub use catalog::{AllowedCallers, Catalog, CatalogOptions, Component, Function};
pub use data_model::{DataModel, MAX_LIST_INDEX};
pub use error::{A2uiError, ErrorKind};
pub use identifier::is_identifier;
pub use pointer::{Pointer, resolve as resolve_path};
pub use schema::validate_common_type;
