//! The web view's side of this computer: who may look at a view and until when, and the
//! outbound link to the Worker that shows it. Nothing here listens.
//!
//! `web/PROTOCOL.md` in the repository describes the frames.

mod frame;
mod identity;
mod link;
mod name;
mod view;

pub use frame::{Command, Event, InputValue, PageFrame};
pub use identity::{Identity, IdentityText};
pub use link::{LinkConfig, LinkError, run};
pub use view::{ClientId, Entry, Opened, Randomness, Refusal, Ticket, ViewId, Views};
