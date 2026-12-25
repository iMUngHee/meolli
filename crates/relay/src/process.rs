//! Bounded child lifetime and newline framing for pager subprocesses.

use std::future::pending;
use std::io::{self, ErrorKind};
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::runtime::Builder;
use tokio::time::{sleep, timeout};

use crate::RelayError;
use crate::wire::MAX_LINE;

const BOM: &[u8] = b"\xef\xbb\xbf";
const MAX_MARKS: usize = 4;
const CLOSE_GRACE: Duration = Duration::from_millis(250);
/// Without it, every call from a service that has no console opens a window.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub(crate) enum Input<'a> {
    Finite(&'a [u8]),
    Wait(&'a AtomicBool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Exit {
    Code(Option<i32>),
    Io,
    TimedOut,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReadEnd {
    Clean,
    Cut,
    Refused,
    Io,
}

pub(crate) struct Execution {
    pub exit: Exit,
    pub read: ReadEnd,
    pub wrote: bool,
}

pub(crate) fn run(
    binary: &Path,
    database: Option<&Path>,
    args: &[&str],
    input: Input<'_>,
    deadline: Duration,
    line: impl FnMut(&[u8]) -> Result<(), ()>,
) -> Result<Execution, RelayError> {
    let runtime = Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
        .map_err(|error| RelayError::Io(error.kind()))?;
    let mut command = Command::new(binary);
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    if let Some(path) = database {
        command.env("PAGER_DB", path);
    }
    runtime.block_on(exchange(&mut command, input, deadline, line))
}

async fn exchange(
    command: &mut Command,
    input: Input<'_>,
    deadline: Duration,
    mut line: impl FnMut(&[u8]) -> Result<(), ()>,
) -> Result<Execution, RelayError> {
    let mut child = command
        .spawn()
        .map_err(|error| RelayError::Spawn(error.kind()))?;
    let stdin = child.stdin.take().expect("stdin was piped");
    let stdout = child.stdout.take().expect("stdout was piped");
    let mut stderr = child.stderr.take().expect("stderr was piped");
    let (writer, held_open, cancel) = match input {
        Input::Finite(data) => (Some((stdin, data)), None, None),
        Input::Wait(cancel) => (None, Some(stdin), Some(cancel)),
    };

    let mut read = ReadEnd::Clean;
    let mut wrote = true;
    let exit = tokio::select! {
        combined = async {
            tokio::join!(
                child.wait(),
                async { read = read_stdout(stdout, &mut line).await; },
                async { tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await },
                async {
                    if let Some((mut stdin, data)) = writer {
                        wrote = stdin.write_all(data).await.is_ok();
                    }
                },
            )
        } => {
            let (status, (), stderr_result, ()) = combined;
            match (status, stderr_result) {
                (Ok(status), Ok(_)) => Exit::Code(status.code()),
                _ => Exit::Io,
            }
        }
        () = sleep(deadline) => Exit::TimedOut,
        () = cancelled(cancel) => Exit::Cancelled,
    };

    let waiting = held_open.is_some();
    drop(held_open);
    if matches!(exit, Exit::Io | Exit::Cancelled | Exit::TimedOut) {
        // A waiting pager notices its stdin closing. Finite calls may
        // instead be stuck in output or in a host wake after committing.
        let clean = waiting && matches!(timeout(CLOSE_GRACE, child.wait()).await, Ok(Ok(_)));
        if !clean && !matches!(child.try_wait(), Ok(Some(_))) {
            let _ = child.kill().await;
        }
    }
    Ok(Execution { exit, read, wrote })
}

async fn cancelled(cancel: Option<&AtomicBool>) {
    if let Some(cancel) = cancel {
        while !cancel.load(Ordering::Relaxed) {
            sleep(Duration::from_millis(20)).await;
        }
    } else {
        pending::<()>().await;
    }
}

async fn read_stdout(
    stdout: impl AsyncRead + Unpin,
    line: &mut impl FnMut(&[u8]) -> Result<(), ()>,
) -> ReadEnd {
    let mut stdout = BufReader::new(stdout);
    let mut first = true;
    let mut buffer = Vec::new();
    loop {
        let extra = if first { MAX_MARKS * BOM.len() } else { 0 };
        let limit = MAX_LINE + extra + 3;
        let limit = u64::try_from(limit).expect("relay line bound fits in u64");
        let result = (&mut stdout)
            .take(limit)
            .read_until(b'\n', &mut buffer)
            .await;
        match result {
            Ok(0) => return ReadEnd::Clean,
            Ok(_) => {}
            Err(_) => return ReadEnd::Io,
        }
        let mut bytes = buffer.as_slice();
        if first {
            for _ in 0..MAX_MARKS {
                let Some(rest) = bytes.strip_prefix(BOM) else {
                    break;
                };
                bytes = rest;
            }
            first = false;
        }
        if bytes.is_empty() {
            return ReadEnd::Clean;
        }
        let Some(content) = bytes.strip_suffix(b"\n") else {
            return if bytes.len() > MAX_LINE {
                ReadEnd::Refused
            } else {
                ReadEnd::Cut
            };
        };
        let content = content.strip_suffix(b"\r").unwrap_or(content);
        if content.len() > MAX_LINE {
            return ReadEnd::Refused;
        }
        if !content.iter().all(u8::is_ascii_whitespace) && line(content).is_err() {
            return ReadEnd::Refused;
        }
        buffer.clear();
    }
}

pub(crate) fn encode<T: serde::Serialize>(items: &[T]) -> io::Result<Vec<u8>> {
    let mut input = Vec::new();
    for row in items {
        let before = input.len();
        serde_json::to_writer(&mut input, row)?;
        if input.len() - before > MAX_LINE {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "pager relay line too long",
            ));
        }
        input.push(b'\n');
    }
    Ok(input)
}
