//! A2UI v1.0 core for meolli.
//!
//! Owns message parsing and validation, surfaces and their data models, and resolution of a
//! surface into a tree. It knows nothing about Discord or about how messages travel; the
//! scope is in `docs/a2ui/core.md`.

mod binding;
mod catalog;
mod data_model;
mod error;
mod identifier;
mod message;
mod pointer;
mod processor;
mod schema;
mod validation;

pub use binding::resolve_value;
pub use catalog::{
    AllowedCallers, Catalog, CatalogOptions, ChildRef, Component, Function, check_call_shape,
    function_calls, is_system_call,
};
pub use data_model::{DataModel, MAX_LIST_INDEX};
pub use error::{A2uiError, ErrorDetail, ErrorKind};
pub use identifier::is_identifier;
pub use message::{MAX_DEPTH, Message, PROTOCOL_VERSION, parse_payload};
pub use pointer::{Pointer, resolve as resolve_path};
pub use processor::{
    MessageProcessor, Outcome, Rejection, StoredComponent, Surface, check_catalog_version,
    error_message, select_catalog,
};
pub use schema::{validate_common_type, validate_outbound};
pub use validation::{DEFAULT_MAX_DEPTH, ROOT_ID, ValidationConfig};
