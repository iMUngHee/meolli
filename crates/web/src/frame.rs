//! What the link carries, parsed once.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{ClientId, Refusal};

/// What the Worker reported, or what became of the link.
#[derive(Clone, PartialEq, Eq)]
pub enum Event {
    /// The Worker accepted this computer. No browser is known to it yet.
    Linked,
    /// The connection is gone and every browser with it; it is being made again.
    Lost,
    Enter {
        client: ClientId,
        ticket: String,
        /// The page has no app yet, or lost the connection before it got one.
        needs_app: bool,
    },
    From {
        client: ClientId,
        frame: PageFrame,
    },
    Left {
        client: ClientId,
    },
}

impl fmt::Debug for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Linked => f.write_str("Linked"),
            Self::Lost => f.write_str("Lost"),
            Self::Enter { client, .. } => write!(f, "Enter({client})"),
            Self::From { client, frame } => write!(f, "From({client}, {frame:?})"),
            Self::Left { client } => write!(f, "Left({client})"),
        }
    }
}

/// What a page says. It comes through the Worker, so nothing in it is trusted.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum PageFrame {
    Draft {
        text: String,
    },
    Input {
        name: String,
        values: BTreeMap<String, InputValue>,
        /// The state of the app that the person saw.
        state: u64,
    },
}

impl fmt::Debug for PageFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Draft { text } => write!(f, "Draft({} bytes)", text.len()),
            Self::Input { values, state, .. } => {
                write!(f, "Input({} values, state {state})", values.len())
            }
        }
    }
}

/// A value of an input. A free text is not one: it would be a message, not a choice.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum InputValue {
    Integer(i64),
    /// One of the strings the session listed; whoever knows the list has to check it.
    Choice(String),
}

/// What the Worker is asked to do.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Command {
    Admit {
        client: ClientId,
        /// Missing when a page returns, which still has its app.
        #[serde(skip_serializing_if = "Option::is_none")]
        app: Option<String>,
        frame: Value,
    },
    Refuse {
        client: ClientId,
        reason: Refusal,
    },
    To {
        client: ClientId,
        frame: Value,
    },
    Close {
        client: ClientId,
        reason: Refusal,
    },
}

impl Command {
    pub(crate) fn client(&self) -> ClientId {
        match self {
            Self::Admit { client, .. }
            | Self::Refuse { client, .. }
            | Self::To { client, .. }
            | Self::Close { client, .. } => *client,
        }
    }
}

/// A frame of the Worker.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Incoming {
    Challenge(String),
    #[expect(
        clippy::empty_enum_variants_with_brackets,
        reason = "the frame's value is an empty object, not null"
    )]
    Linked {},
    #[serde(rename_all = "camelCase")]
    Enter {
        client: u64,
        ticket: String,
        needs_app: bool,
    },
    From {
        client: u64,
        frame: PageFrame,
    },
    Left {
        client: u64,
    },
}
