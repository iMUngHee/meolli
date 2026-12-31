//! Typed transport for the pinned pager relay CLI and its session list.

mod process;
mod roster;
mod wire;

use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use process::{Execution, Exit, Input, ReadEnd};

pub use roster::{Activity, Client, Presence, Session};
pub use wire::{
    Header, IncomingRecord, Kind, Link, MAX_BATCH, MAX_BODY_BYTES, Metadata, Origin, Record,
    RelayResult, Status, StoreId, StorePair, Version,
};

const PEER: &str = "discord";
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
const MIN_WAIT: Duration = Duration::from_secs(1);
const MAX_WAIT: Duration = Duration::from_secs(3600);

/// A failure to run, validate or pair the pager transport.
#[derive(Debug, thiserror::Error)]
pub enum RelayError {
    #[error("invalid pager store ID")]
    InvalidStoreId,
    #[error("the expected pager and meolli stores must be distinct")]
    SameStore,
    #[error("configured pager store is {expected}, but the binary opened {actual}")]
    WrongPager { expected: StoreId, actual: StoreId },
    #[error("pager peer discord is paired to {actual}, expected {expected}")]
    WrongPeer { expected: StoreId, actual: StoreId },
    #[error("could not spawn pager ({0:?})")]
    Spawn(ErrorKind),
    #[error("pager subprocess I/O failed ({0:?})")]
    Io(ErrorKind),
    #[error("pager subprocess returned an invalid protocol response")]
    Protocol,
    #[error("pager relay input failed validation")]
    InvalidRecord,
    #[error("pager relay batch must contain between one and {MAX_BATCH} records")]
    Limit,
    #[error("pager relay wait duration must be between one second and one hour")]
    WaitDuration,
    #[error("pager subprocess exceeded its deadline")]
    Timeout,
    #[error("pager subprocess failed with exit status {0:?}")]
    Exit(Option<i32>),
}

/// How the caller wants to establish the peer registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairMode {
    /// Reuse an exact match or add a missing peer.
    Ensure,
    /// Explicitly replace the registered peer's current link.
    Rebind,
}

/// The conclusion of a finite relay call, separate from its complete output prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Complete,
    Deferred,
    Refused,
    Retry,
    Cut,
    TimedOut,
}

/// Complete validated lines, usable even when the process stopped mid-batch.
#[derive(Debug)]
pub struct Batch<T> {
    pub lines: Vec<T>,
    pub end: End,
}

/// The advisory answer from a wait operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    Ready,
    Elapsed,
    PollFallback,
    Retry,
    Cancelled,
}

/// The pager executable and optional database override for the Discord peer.
///
/// Calls block the calling thread. Run them on a dedicated worker outside an
/// async task.
#[derive(Debug, Clone)]
pub struct Pager {
    binary: PathBuf,
    db_override: Option<PathBuf>,
    timeout: Duration,
}

impl Pager {
    #[must_use]
    pub fn new(binary: impl Into<PathBuf>, db_override: Option<PathBuf>) -> Self {
        Self {
            binary: binary.into(),
            db_override,
            timeout: DEFAULT_TIMEOUT,
        }
    }

    /// Sets the deadline for finite commands and the grace added to a pager wait.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Reads the ID of the pager store opened by this executable.
    ///
    /// # Errors
    ///
    /// The process failed or returned a malformed ID.
    pub fn id(&self) -> Result<StoreId, RelayError> {
        let mut id = None;
        let execution = self.finite(&["relay", "id"], &[], |line| {
            if id.is_some() {
                return Err(());
            }
            id = Some(
                std::str::from_utf8(line)
                    .map_err(|_error| ())?
                    .parse()
                    .map_err(|_error| ())?,
            );
            Ok(())
        })?;
        execution.require_complete()?;
        id.ok_or(RelayError::Protocol)
    }

    /// Lists the sessions that ran recently or still run, the most recently active first.
    ///
    /// # Errors
    ///
    /// The process failed or its table has an unknown format.
    pub fn sessions(&self) -> Result<Vec<Session>, RelayError> {
        let mut sessions = None;
        let execution = self.finite(&["who", "--json"], &[], |line| {
            if sessions.is_some() {
                return Err(());
            }
            sessions = Some(roster::from_json(line)?);
            Ok(())
        })?;
        // The pinned pager rejects --json with status 1 and no stdout.
        // Never reinterpret malformed JSON as a legacy roster.
        if !matches!(
            (execution.exit, execution.read),
            (Exit::Code(Some(1)), ReadEnd::Clean)
        ) || sessions.is_some()
        {
            execution.require_complete()?;
            return sessions.ok_or(RelayError::Protocol);
        }
        let mut table = roster::Table::default();
        let execution = self.finite(&["who"], &[], |line| table.read(line))?;
        execution.require_complete()?;
        if table.complete() {
            Ok(table.sessions)
        } else {
            Err(RelayError::Protocol)
        }
    }

    /// Pairs the fixed Discord peer with the expected meolli store.
    ///
    /// # Errors
    ///
    /// Either identity disagrees, the registration is refused, or the process fails.
    pub fn pair(&self, stores: &StorePair, mode: PairMode) -> Result<(), RelayError> {
        if stores.pager == stores.meolli {
            return Err(RelayError::SameStore);
        }
        let actual = self.id()?;
        if actual != stores.pager {
            return Err(RelayError::WrongPager {
                expected: stores.pager.clone(),
                actual,
            });
        }
        if mode == PairMode::Ensure
            && let Some(actual) = self.peer_store()?
        {
            return match_peer(&stores.meolli, actual);
        }
        let operation = match mode {
            PairMode::Ensure => "add",
            PairMode::Rebind => "rebind",
        };
        let result = self
            .finite(
                &["peer", operation, PEER, "--store", stores.meolli.as_str()],
                &[],
                |_| Ok(()),
            )?
            .require_complete();
        if mode == PairMode::Ensure && result.is_err() {
            // A concurrent add or a lost reply may have established the peer.
            if let Ok(Some(actual)) = self.peer_store() {
                return match_peer(&stores.meolli, actual);
            }
        }
        result
    }

    /// Reads a bounded prefix of messages offered by pager for Discord.
    ///
    /// # Errors
    ///
    /// The requested batch limit is invalid or the executable cannot start.
    pub fn out(
        &self,
        stores: &StorePair,
        limit: usize,
    ) -> Result<Batch<IncomingRecord>, RelayError> {
        if !(1..=MAX_BATCH).contains(&limit) {
            return Err(RelayError::Limit);
        }
        let mut lines: Vec<IncomingRecord> = Vec::new();
        let execution = self.finite(
            &[
                "relay",
                "out",
                "--peer",
                PEER,
                "--limit",
                &limit.to_string(),
            ],
            &[],
            |line| {
                if lines.len() == limit {
                    return Err(());
                }
                let record = wire::decode_record(line, stores)?;
                if lines
                    .last()
                    .is_some_and(|previous| !record.link().follows(previous.link()))
                {
                    return Err(());
                }
                let unsupported = matches!(record, IncomingRecord::Unsupported { .. });
                lines.push(record);
                if unsupported { Err(()) } else { Ok(()) }
            },
        )?;
        Ok(Batch {
            lines,
            end: execution.end(),
        })
    }

    /// Imports meolli's stored messages and correlates every result to its input.
    ///
    /// # Errors
    ///
    /// The input is invalid, too large or out of order, or the executable cannot start.
    pub fn import(
        &self,
        stores: &StorePair,
        records: &[Record],
    ) -> Result<Batch<RelayResult>, RelayError> {
        if records.is_empty() {
            return Ok(Batch {
                lines: Vec::new(),
                end: End::Complete,
            });
        }
        if records.len() > MAX_BATCH {
            return Err(RelayError::Limit);
        }
        if records.iter().any(|record| !record.valid_import(stores))
            || records
                .windows(2)
                .any(|rows| !rows[1].link.follows(&rows[0].link))
        {
            return Err(RelayError::InvalidRecord);
        }
        let input = process::encode(records).map_err(|_error| RelayError::InvalidRecord)?;
        let mut lines: Vec<RelayResult> = Vec::new();
        let execution = self.finite(&["relay", "in", "--peer", PEER], &input, |line| {
            let expected = records.get(lines.len()).ok_or(())?;
            let result: RelayResult = serde_json::from_slice(line).map_err(|_error| ())?;
            if !result.matches(expected) || lines.last().is_some_and(|last| !last.status.is_final())
            {
                return Err(());
            }
            lines.push(result);
            Ok(())
        })?;
        let end = match (execution.end(), lines.last().map(|line| line.status)) {
            (_, Some(Status::Refused)) => End::Refused,
            (End::Complete | End::Retry, Some(Status::Deferred)) => End::Deferred,
            (End::Complete, _) if lines.len() != records.len() => End::Cut,
            (end, _) => end,
        };
        Ok(Batch { lines, end })
    }

    /// Applies correlated results to pager's active outbound queue.
    ///
    /// Pager applies the final statuses and ignores a refused or deferred result.
    ///
    /// # Errors
    ///
    /// The input is invalid, too large, or the executable cannot start.
    pub fn ack(&self, stores: &StorePair, results: &[RelayResult]) -> Result<End, RelayError> {
        if results.is_empty() {
            return Ok(End::Complete);
        }
        if results.len() > MAX_BATCH {
            return Err(RelayError::Limit);
        }
        if results.iter().any(|result| !result.valid_ack(stores)) {
            return Err(RelayError::InvalidRecord);
        }
        let input = process::encode(results).map_err(|_error| RelayError::InvalidRecord)?;
        Ok(self
            .finite(&["relay", "ack", "--peer", PEER], &input, |_| Err(()))?
            .end())
    }

    /// Waits for outbound work while keeping the child's stdin open.
    ///
    /// # Errors
    ///
    /// The duration is outside pager's supported range, the executable cannot
    /// start, or stdout does not match the wait contract.
    pub fn wait(&self, duration: Duration, cancelled: &AtomicBool) -> Result<Wait, RelayError> {
        if !(MIN_WAIT..=MAX_WAIT).contains(&duration) {
            return Err(RelayError::WaitDuration);
        }
        let mut answer = None;
        let args = [
            "relay",
            "wait",
            "--peer",
            PEER,
            "--timeout",
            &format!("{}ms", duration.as_millis()),
        ];
        let execution = process::run(
            &self.binary,
            self.db_override.as_deref(),
            &args,
            Input::Wait(cancelled),
            duration.saturating_add(self.timeout),
            |line| {
                if answer.is_some() {
                    return Err(());
                }
                answer = Some(match line {
                    b"ready" => Wait::Ready,
                    b"timeout" => Wait::Elapsed,
                    _ => return Err(()),
                });
                Ok(())
            },
        )?;
        match (execution.exit, execution.read, answer) {
            (Exit::Cancelled, _, _) => Ok(Wait::Cancelled),
            (Exit::Code(Some(0)), ReadEnd::Clean, answer) => Ok(answer.unwrap_or(Wait::Cancelled)),
            (Exit::Code(Some(2)), ReadEnd::Clean, None) => Ok(Wait::PollFallback),
            (_, ReadEnd::Refused, _) | (Exit::Code(Some(2)), _, _) => Err(RelayError::Protocol),
            _ => Ok(Wait::Retry),
        }
    }

    fn finite(
        &self,
        args: &[&str],
        input: &[u8],
        line: impl FnMut(&[u8]) -> Result<(), ()>,
    ) -> Result<Execution, RelayError> {
        process::run(
            &self.binary,
            self.db_override.as_deref(),
            args,
            Input::Finite(input),
            self.timeout,
            line,
        )
    }

    fn peer_store(&self) -> Result<Option<StoreId>, RelayError> {
        enum Table {
            Start,
            Empty,
            Rows,
        }
        let mut table = Table::Start;
        let mut id = None;
        let execution = self.finite(&["peer", "ls"], &[], |line| {
            let text = std::str::from_utf8(line).map_err(|_error| ())?;
            let mut fields = text.split_ascii_whitespace();
            match table {
                Table::Start if fields.clone().eq(["NAME", "STORE", "PENDING", "SEQ"]) => {
                    table = Table::Rows;
                }
                Table::Start if text.starts_with("no peers ") => table = Table::Empty,
                Table::Rows => {
                    let name = fields.next().ok_or(())?;
                    let store: StoreId = fields.next().ok_or(())?.parse().map_err(|_error| ())?;
                    let mut counts = 0;
                    for field in fields {
                        field.parse::<u64>().map_err(|_error| ())?;
                        counts += 1;
                    }
                    if counts != 2 || (name == PEER && id.replace(store).is_some()) {
                        return Err(());
                    }
                }
                Table::Start | Table::Empty => return Err(()),
            }
            Ok(())
        })?;
        execution.require_complete()?;
        if matches!(table, Table::Start) {
            Err(RelayError::Protocol)
        } else {
            Ok(id)
        }
    }
}

impl Execution {
    fn end(&self) -> End {
        match (self.exit, self.read) {
            (_, ReadEnd::Refused) | (Exit::Code(Some(2)), _) => End::Refused,
            (Exit::TimedOut, _) => End::TimedOut,
            (Exit::Code(Some(3)), _) | (_, ReadEnd::Cut) => End::Cut,
            (Exit::Code(Some(0)), ReadEnd::Clean) if self.wrote => End::Complete,
            _ => End::Retry,
        }
    }

    fn require_complete(&self) -> Result<(), RelayError> {
        match self.end() {
            End::Complete => Ok(()),
            End::Refused => Err(RelayError::Protocol),
            End::Cut => Err(RelayError::Io(ErrorKind::UnexpectedEof)),
            End::TimedOut => Err(RelayError::Timeout),
            End::Retry | End::Deferred => {
                let code = match self.exit {
                    Exit::Code(code) => code,
                    Exit::Io | Exit::TimedOut | Exit::Cancelled => None,
                };
                Err(RelayError::Exit(code))
            }
        }
    }
}

fn match_peer(expected: &StoreId, actual: StoreId) -> Result<(), RelayError> {
    if &actual == expected {
        Ok(())
    } else {
        Err(RelayError::WrongPeer {
            expected: expected.clone(),
            actual,
        })
    }
}
