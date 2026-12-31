//! What the local Gaebu says about its teams. Every field a card can do without is optional, so
//! that another version of Gaebu still fills the rest.
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;

/// What a question that names a token gets.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(super) enum Answer {
    Board(Board),
    /// Until the end of the wait the board was the one named.
    Same {
        #[serde(rename = "unchanged")]
        _unchanged: bool,
    },
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct Board {
    /// Names what the board shows. `follow` answers once another one is due.
    #[serde(default)]
    pub token: String,
    pub teams: Vec<Team>,
    #[serde(default)]
    pub user_queue: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct Team {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub bus: Vec<Unit>,
    pub schedule: Option<Schedule>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct Unit {
    pub members: Vec<Member>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct Member {
    pub id: String,
    pub alias: Option<String>,
    pub binding: String,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct Schedule {
    /// The open work, in the order it is to be done.
    #[serde(default)]
    pub items: Vec<Item>,
    #[serde(default)]
    pub finished: Vec<Finished>,
    /// Why Gaebu could not read the open work, in its own form.
    pub error: Option<Value>,
    /// The same for the finished work.
    pub finished_error: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct Item {
    pub title: String,
    #[serde(default)]
    pub stage: String,
    #[serde(default)]
    pub dispatches: Vec<Dispatch>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct Dispatch {
    pub status: String,
    pub assignee: Assignee,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct Assignee {
    pub id: String,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct Finished {
    pub title: String,
    pub at: i64,
    #[serde(default)]
    pub workers: Vec<String>,
}

/// The board with the work finished since a time. With a token it answers when the board
/// differs from that one, or after `wait`. Gaebu before 0.13.0 refuses the question.
pub(super) async fn follow(
    gaebu: &Path,
    finished_since: i64,
    token: Option<&str>,
    wait: Duration,
) -> Option<Answer> {
    let mut args = vec!["--finished-since".to_owned(), finished_since.to_string()];
    if let Some(token) = token {
        args.extend(["--since".to_owned(), token.to_owned()]);
        args.extend(["--wait".to_owned(), wait.as_secs().to_string()]);
    }
    read(gaebu, "board", &args).await
}

pub(super) async fn read<T: DeserializeOwned>(
    program: &Path,
    command: &str,
    args: &[String],
) -> Option<T> {
    let output = tokio::process::Command::new(program)
        .args([command, "--json"])
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .ok()?;
    output
        .status
        .success()
        .then(|| serde_json::from_slice(&output.stdout).ok())?
}
