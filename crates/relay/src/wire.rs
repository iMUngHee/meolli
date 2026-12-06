//! The pinned pager JSON Lines record types.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::RelayError;

pub const MAX_BATCH: usize = 1000;
pub const MAX_BODY_BYTES: usize = 64 * 1024;
pub(crate) const MAX_LINE: usize = 1024 * 1024;
const MAX_LABEL: usize = 1024;
const MAX_NAME: usize = 128;
const MAX_TOOL: usize = 16;

/// The 32 lowercase hexadecimal digits that identify one store.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct StoreId(String);

impl StoreId {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for StoreId {
    type Err = RelayError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::try_from(value.to_owned())
    }
}

impl TryFrom<String> for StoreId {
    type Error = RelayError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.len() != 32
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(RelayError::InvalidStoreId);
        }
        Ok(Self(value))
    }
}

impl From<StoreId> for String {
    fn from(value: StoreId) -> Self {
        value.0
    }
}

impl fmt::Display for StoreId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// The expected identities for both directions of a paired transport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorePair {
    pub pager: StoreId,
    pub meolli: StoreId,
}

/// The position of a record on this particular link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub store: StoreId,
    pub id: String,
    pub seq: i64,
}

impl Link {
    pub(crate) fn valid(&self) -> bool {
        !self.id.is_empty() && self.seq > 0
    }

    /// Whether this is the next position on the same link.
    #[must_use]
    pub fn follows(&self, previous: &Self) -> bool {
        self.store == previous.store
            && self.id == previous.id
            && previous.seq.checked_add(1) == Some(self.seq)
    }
}

/// The stable identity of a message across link rebinds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    pub store: StoreId,
    pub id: i64,
}

/// The wire versions this implementation understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "i64", into = "i64")]
pub enum Version {
    V1,
    V2,
}

impl From<Version> for i64 {
    fn from(version: Version) -> Self {
        match version {
            Version::V1 => 1,
            Version::V2 => 2,
        }
    }
}

impl TryFrom<i64> for Version {
    type Error = RelayError;

    fn try_from(number: i64) -> Result<Self, Self::Error> {
        match number {
            1 => Ok(Self::V1),
            2 => Ok(Self::V2),
            _ => Err(RelayError::Protocol),
        }
    }
}

/// The record discriminator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Msg,
    Result,
}

/// Optional work signals carried with a pager record.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Metadata {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activity: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_id: Option<String>,
}

impl fmt::Debug for Metadata {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Metadata").finish_non_exhaustive()
    }
}

/// A message written to or received from pager.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    #[serde(rename = "v")]
    pub version: Version,
    pub kind: Kind,
    pub link: Link,
    pub origin: Origin,
    pub dst_store: StoreId,
    pub to: String,
    pub from: Option<String>,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    pub hop: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent_at: Option<String>,
    pub body: String,
    #[serde(flatten)]
    pub metadata: Metadata,
}

impl fmt::Debug for Record {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Record")
            .field("version", &self.version)
            .field("link", &self.link)
            .field("origin", &self.origin)
            .finish_non_exhaustive()
    }
}

impl Record {
    /// Constructs an ordinary v1 message from a place to a local alias.
    #[must_use]
    pub fn message(
        link: Link,
        origin: Origin,
        dst_store: StoreId,
        to: String,
        from: Option<String>,
        label: String,
        body: String,
    ) -> Self {
        Self {
            version: Version::V1,
            kind: Kind::Msg,
            link,
            origin,
            dst_store,
            to,
            from,
            label,
            tool: None,
            hop: 0,
            sent_at: None,
            body,
            metadata: Metadata::default(),
        }
    }

    pub(crate) fn valid_import(&self, stores: &StorePair) -> bool {
        self.kind == Kind::Msg
            && place(
                &self.link,
                &self.origin,
                &self.dst_store,
                &stores.meolli,
                &stores.pager,
            )
            && !self.to.trim().is_empty()
            && !self.to.contains('@')
            && self.to.len() <= MAX_NAME
            && self.from.as_ref().is_none_or(|name| name.len() <= MAX_NAME)
            && self.label.len() <= MAX_LABEL
            && self.tool.as_ref().is_none_or(|tool| tool.len() <= MAX_TOOL)
            && self.hop >= 0
            && self.body.len() <= MAX_BODY_BYTES
            && (self.version == Version::V2
                || (self.hop <= 3 && self.metadata == Metadata::default()))
    }
}

/// The stable addressing fields available even for an unsupported version.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Header {
    #[serde(rename = "v")]
    pub version: i64,
    pub kind: Kind,
    pub link: Link,
    pub origin: Origin,
    pub dst_store: StoreId,
}

/// A validated output line, including the original JSON bytes for replay checks.
#[derive(Clone)]
pub enum IncomingRecord {
    Supported { record: Box<Record>, wire: Vec<u8> },
    Unsupported { header: Header, wire: Vec<u8> },
}

impl IncomingRecord {
    #[must_use]
    pub fn link(&self) -> &Link {
        match self {
            Self::Supported { record, .. } => &record.link,
            Self::Unsupported { header, .. } => &header.link,
        }
    }

    #[must_use]
    pub fn origin(&self) -> &Origin {
        match self {
            Self::Supported { record, .. } => &record.origin,
            Self::Unsupported { header, .. } => &header.origin,
        }
    }

    /// The complete pager JSON line without its terminator.
    #[must_use]
    pub fn wire(&self) -> &[u8] {
        match self {
            Self::Supported { wire, .. } | Self::Unsupported { wire, .. } => wire,
        }
    }
}

impl fmt::Debug for IncomingRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Supported { record, .. } => f.debug_tuple("Supported").field(record).finish(),
            Self::Unsupported { header, .. } => f.debug_tuple("Unsupported").field(header).finish(),
        }
    }
}

/// The disposition of one message as reported by its receiving store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Imported,
    Duplicate,
    Rejected,
    Deferred,
    Refused,
}

impl Status {
    #[must_use]
    pub fn is_final(self) -> bool {
        matches!(self, Self::Imported | Self::Duplicate | Self::Rejected)
    }
}

/// A result correlated to the original record's entire link position and origin.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayResult {
    #[serde(rename = "v")]
    pub version: Version,
    pub kind: Kind,
    pub store: StoreId,
    pub max_v: i64,
    pub link: Link,
    pub origin_id: i64,
    pub status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<u64>,
}

impl RelayResult {
    /// Constructs an answer to a record received from pager.
    #[must_use]
    pub fn answer(record: &IncomingRecord, status: Status, reason: Option<String>) -> Self {
        let (version, store) = match record {
            IncomingRecord::Supported { record, .. } => (record.version, &record.dst_store),
            IncomingRecord::Unsupported { header, .. } => (Version::V2, &header.dst_store),
        };
        Self {
            version,
            kind: Kind::Result,
            store: store.clone(),
            max_v: i64::from(Version::V2),
            link: record.link().clone(),
            origin_id: record.origin().id,
            status,
            reason,
            retry_after_ms: None,
        }
    }

    pub(crate) fn matches(&self, record: &Record) -> bool {
        self.kind == Kind::Result
            && self.version == record.version
            && self.max_v >= i64::from(self.version)
            && self.store == record.dst_store
            && self.link == record.link
            && self.origin_id == record.origin.id
    }

    pub(crate) fn valid_ack(&self, stores: &StorePair) -> bool {
        self.kind == Kind::Result
            && self.max_v >= i64::from(self.version)
            && self.store == stores.meolli
            && self.link.store == stores.pager
            && self.link.valid()
            && self.origin_id > 0
    }
}

impl fmt::Debug for RelayResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RelayResult")
            .field("version", &self.version)
            .field("store", &self.store)
            .field("link", &self.link)
            .field("origin_id", &self.origin_id)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

pub(crate) fn decode_record(line: &[u8], stores: &StorePair) -> Result<IncomingRecord, ()> {
    let value: Value = serde_json::from_slice(line).map_err(|_error| ())?;
    let version = value["v"].as_i64().ok_or(())?;
    if version > i64::from(Version::V2) {
        let header: Header = serde_json::from_value(value).map_err(|_error| ())?;
        if header.kind == Kind::Msg
            && place(
                &header.link,
                &header.origin,
                &header.dst_store,
                &stores.pager,
                &stores.meolli,
            )
        {
            return Ok(IncomingRecord::Unsupported {
                header,
                wire: line.to_vec(),
            });
        }
        return Err(());
    }
    if value.get("via").is_some() {
        return Err(());
    }
    let record: Record = serde_json::from_value(value).map_err(|_error| ())?;
    if record.kind == Kind::Msg
        && place(
            &record.link,
            &record.origin,
            &record.dst_store,
            &stores.pager,
            &stores.meolli,
        )
    {
        Ok(IncomingRecord::Supported {
            record: Box::new(record),
            wire: line.to_vec(),
        })
    } else {
        Err(())
    }
}

fn place(
    link: &Link,
    origin: &Origin,
    destination: &StoreId,
    sender: &StoreId,
    receiver: &StoreId,
) -> bool {
    link.valid()
        && &link.store == sender
        && &origin.store == sender
        && origin.id > 0
        && destination == receiver
}
