//! The commands with which a session finds, creates and changes things in the served server.

#[cfg(test)]
mod tests;

use std::fs;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use clap::{Args, ValueEnum};
use meolli_discord::{DiscordClient, Error as DiscordError, NewKind, ServerChannel, same_name};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::live::{configured_client, write_private};
use crate::runtime::{lock_state, state_path};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// How long to wait for another session that is creating a channel.
const TURN: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, ValueEnum)]
enum Kind {
    Text,
    Voice,
    Announcement,
    Forum,
}

#[derive(Debug, Args)]
pub(crate) struct Channel {
    name: String,
    #[arg(long, value_enum, default_value = "text")]
    kind: Kind,
    #[arg(long)]
    topic: Option<String>,
    /// Let everyone in the server read it, not only those who can read the home channel.
    #[arg(long)]
    everyone: bool,
    /// Create it although an earlier attempt got no answer and the channel is not there.
    #[arg(long)]
    retry: bool,
}

/// A creation whose outcome is not known yet.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Attempt {
    guild: String,
    name: String,
    kind: String,
}

impl Attempt {
    /// Whether both would make the channel that Discord gives the same name.
    fn repeats(&self, other: &Self) -> bool {
        self.guild == other.guild && self.kind == other.kind && same_name(&self.name, &other.name)
    }
}

impl From<Kind> for NewKind {
    fn from(kind: Kind) -> Self {
        match kind {
            Kind::Text => Self::Text,
            Kind::Voice => Self::Voice,
            Kind::Announcement => Self::Announcement,
            Kind::Forum => Self::Forum,
        }
    }
}

/// Lists the server's channels with the addresses for messages.
pub(crate) fn channels() -> Result<()> {
    let discord = server()?;
    for channel in discord.channels()? {
        println!("{}", line(&discord, &channel));
    }
    Ok(())
}

/// Finds or creates a channel and says how to use it.
pub(crate) fn channel(wanted: &Channel) -> Result<()> {
    let discord = server()?;
    let attempts = state_path()?.with_file_name("channels.json");
    let _turn = turn(&attempts)?;
    let (channel, created) = settle(&discord, wanted, &attempts)?;
    println!("{}", line(&discord, &channel));
    println!(
        "{}",
        if created {
            "Created."
        } else {
            "It was there already."
        }
    );
    if !channel.is_closed(discord.guild()) {
        println!("Everyone in the server can read it.");
    }
    if matches!(wanted.kind, Kind::Text | Kind::Announcement) {
        println!(
            "When your user leaves the terminal, away-c{}@discord opens your room there.",
            channel.id
        );
    }
    Ok(())
}

/// Makes one request of Discord's API and prints the answer.
pub(crate) fn api(method: &str, path: &str, body: Option<&str>) -> Result<()> {
    let body: Option<Value> = body
        .map(serde_json::from_str)
        .transpose()
        .map_err(|error| format!("the body is not JSON ({error})"))?;
    let answer = server()?
        .call(method, path, body.as_ref())
        .map_err(explained)?;
    if !answer.is_null() {
        println!("{}", serde_json::to_string_pretty(&answer)?);
    }
    Ok(())
}

fn server() -> Result<DiscordClient> {
    let discord = configured_client()?;
    if !discord.whole_server() {
        return Err(
            "meolli serves only its home channel. `meolli discord setup --whole-server` opens \
             the rest of the server to it, which is your user's decision."
                .into(),
        );
    }
    Ok(discord)
}

fn line(discord: &DiscordClient, channel: &ServerChannel) -> String {
    let home = if channel.id == discord.home_channel() {
        " (home)"
    } else {
        ""
    };
    let topic = channel.topic.as_deref().unwrap_or_default();
    let topic = topic.lines().next().unwrap_or_default();
    format!(
        "c{} {} #{}{home} {topic}",
        channel.id,
        channel.kind(),
        channel.name
    )
    .trim_end()
    .to_owned()
}

fn turn(attempts: &Path) -> Result<fs::File> {
    let started = Instant::now();
    loop {
        match lock_state(attempts) {
            // The file cannot be opened, so waiting for others does not help.
            Err(error) if error.is::<std::io::Error>() => return Err(error),
            Err(_) if started.elapsed() < TURN => thread::sleep(Duration::from_millis(100)),
            Err(_) => return Err("another session is still creating a channel".into()),
            turn => return turn,
        }
    }
}

/// Returns the channel and whether this call created it.
fn settle(discord: &DiscordClient, wanted: &Channel, file: &Path) -> Result<(ServerChannel, bool)> {
    let kind = NewKind::from(wanted.kind);
    let attempt = Attempt {
        guild: discord.guild().to_string(),
        name: wanted.name.clone(),
        kind: format!("{kind:?}"),
    };
    let mut open: Vec<Attempt> = match fs::read(file) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error.into()),
    };
    let is_open = open.iter().any(|other| other.repeats(&attempt));
    let finish = |open: &mut Vec<Attempt>| -> Result<()> {
        open.retain(|other| !other.repeats(&attempt));
        write_private(file, &serde_json::to_vec(open)?)?;
        Ok(())
    };
    if let Some(found) = find(discord, &wanted.name, kind)? {
        if is_open {
            finish(&mut open)?;
        }
        return Ok((found, false));
    }
    if is_open && !wanted.retry {
        return Err(format!(
            "an earlier attempt to create #{} got no answer, and Discord does not list it. Look \
             for it in Discord, then use --retry.",
            wanted.name
        )
        .into());
    }
    if !is_open {
        // Stored first, so that an interrupted attempt is not simply repeated.
        open.push(attempt.clone());
        write_private(file, &serde_json::to_vec(&open)?)?;
    }
    let made = discord.create_channel(&wanted.name, kind, wanted.topic.as_deref(), wanted.everyone);
    let created = match made {
        Err(DiscordError::Uncertain) => match find(discord, &wanted.name, kind)? {
            Some(found) => found,
            None => return Err(DiscordError::Uncertain.into()),
        },
        Err(error) => {
            finish(&mut open)?;
            return Err(explained(error));
        }
        Ok(created) => created,
    };
    finish(&mut open)?;
    Ok((created, true))
}

fn find(discord: &DiscordClient, name: &str, kind: NewKind) -> Result<Option<ServerChannel>> {
    let mut found = discord.channels()?;
    found.retain(|channel| channel.is(name, kind));
    if found.len() > 1 {
        let ids: Vec<_> = found.iter().map(|channel| line(discord, channel)).collect();
        return Err(format!("several channels have this name:\n{}", ids.join("\n")).into());
    }
    Ok(found.pop())
}

/// Adds what Discord says is wrong, which its error leaves out of logs.
fn explained(error: DiscordError) -> Box<dyn std::error::Error> {
    match error.detail() {
        Some(detail) => format!("{error}: {detail}").into(),
        None => error.into(),
    }
}
