//! Saves verified Discord setup and connects the local pager peer, skill and service.

use std::error::Error;
use std::fs;
use std::io::{self, ErrorKind, Read};
use std::path::Path;
use std::time::{Duration, Instant};

use clap::Args;
use meolli_discord::{DiscordClient, Error as DiscordError, Setup, SetupTarget, Snowflake, Target};
use meolli_store::Store;
use serde_json::Value;

use crate::live::{configuration_paths, read_token, write_private};
use crate::runtime::relay::{Bridge, installed};
use crate::runtime::{lock_state, state_path};
use crate::service::{self, Service};

/// How often and how long setup looks for the approval of an invite.
const LOOK: Duration = Duration::from_secs(5);
const PATIENCE: Duration = Duration::from_secs(600);

#[derive(Debug, Args)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each one is a command line flag"
)]
pub(crate) struct Arguments {
    /// Discord server ID for the first installation. Needed only when the bot is in several.
    #[arg(long)]
    guild: Option<Snowflake>,
    /// Additional Discord member ID allowed in the private channel.
    #[arg(long = "allow-user")]
    allowed_users: Vec<Snowflake>,
    /// The server is for meolli only, so give it meolli's name and icon.
    #[arg(long)]
    own_server: bool,
    /// Listen and answer in every channel of the server, not only in the home channel.
    #[arg(long)]
    whole_server: bool,
    /// Go back to the home channel alone.
    #[arg(long, conflicts_with = "whole_server")]
    home_only: bool,
    /// Read an initial bot token from standard input.
    #[arg(long)]
    token_stdin: bool,
    /// Retry an unresolved create after checking the server for the original channel.
    #[arg(long)]
    retry_channel_create: bool,
    /// Do not install or start the background service.
    #[arg(long)]
    no_service: bool,
}

pub(crate) fn run(args: Arguments) -> Result<(), Box<dyn Error>> {
    let service = if args.no_service {
        None
    } else {
        Service::find()?
    };
    // This may wait for a person, so a running service goes on meanwhile.
    let target = configure(args)?;
    let Some(service) = service else {
        connect(&target)?;
        println!("Run meolli discord serve to start the connection.");
        return Ok(());
    };
    let ran = service.stop()?;
    if let Err(error) = connect(&target).and_then(|()| service.install()) {
        if ran && let Err(restart) = service::start() {
            eprintln!("{restart}");
        }
        return Err(error);
    }
    println!("The meolli service is running and starts at every login.");
    Ok(())
}

/// Repeats an inspection until the person has approved the invite it asks for.
///
/// Returns the last answer when that takes longer than `patience`.
fn approved(
    mut inspect: impl FnMut() -> Result<Setup, DiscordError>,
    look: Duration,
    patience: Duration,
) -> Result<Setup, DiscordError> {
    let started = Instant::now();
    let mut shown = None;
    loop {
        match inspect() {
            Ok(Setup::Invite { url, reason }) => {
                if started.elapsed() >= patience {
                    return Ok(Setup::Invite { url, reason });
                }
                let invite = (url, reason);
                if shown.as_ref() != Some(&invite) {
                    let (url, reason) = &invite;
                    if let Some(reason) = reason {
                        println!("{reason}");
                    }
                    println!(
                        "Open this link and approve the bot. Setup then goes on by itself.\n{url}"
                    );
                    shown = Some(invite);
                }
            }
            Err(error)
                if shown.is_some() && !error.is_refusal() && started.elapsed() < patience =>
            {
                tracing::debug!(reason = %error, "Discord setup will look again");
            }
            result => return result,
        }
        std::thread::sleep(look);
    }
}

/// Settles the channel with Discord and saves the configuration.
fn configure(args: Arguments) -> Result<Target, Box<dyn Error>> {
    let _lock = lock_state(&state_path()?.with_file_name("setup"))?;
    let (config, token_path) = configuration_paths()?;
    let pending = config.with_extension("setup-pending");
    let pending_intent: Option<Value> = read_json(&pending)?;
    let saved: Option<Target> = read_json(&config)?;

    let token = if args.token_stdin {
        let mut token = String::new();
        io::stdin().take(4097).read_to_string(&mut token)?;
        if token.len() > 4096
            || token.trim().is_empty()
            || token.trim().bytes().any(|byte| byte.is_ascii_whitespace())
        {
            return Err("invalid Discord bot token".into());
        }
        if saved.is_some()
            && token_path.try_exists()?
            && read_token(&token_path)?.trim() != token.trim()
        {
            return Err("an existing installation already has a bot token".into());
        }
        write_private(&token_path, token.trim().as_bytes())?;
        token
    } else {
        read_token(&token_path)?
    };

    let requested = SetupTarget {
        guild: args.guild,
        allowed_users: args.allowed_users,
        own_server: args.own_server,
        whole_server: (args.whole_server || args.home_only).then_some(args.whole_server),
    };
    let inspect = || Setup::inspect(&token, saved.clone(), requested.clone());
    let target = match approved(inspect, LOOK, PATIENCE)? {
        Setup::Invite { .. } => {
            return Err("nobody approved the bot; run the same command again to go on".into());
        }
        Setup::Ready(target) => target,
        Setup::Create(channel) => {
            let intent = channel.intent()?;
            if let Some(previous) = &pending_intent {
                if previous != &intent {
                    return Err(
                        "an unfinished channel creation belongs to different setup options".into(),
                    );
                }
                if !args.retry_channel_create {
                    return Err("the previous channel create is unresolved; check the guild before using --retry-channel-create".into());
                }
            }
            write_private(&pending, &serde_json::to_vec(&intent)?)?;
            channel.create()?
        }
    };
    write_private(&config, &serde_json::to_vec_pretty(&target)?)?;
    if pending.try_exists()? {
        fs::remove_file(pending)?;
    }
    let discord = DiscordClient::new(target.clone(), &token)?;
    furnish(&discord, args.own_server);
    if discord.whole_server() {
        explain_reach(&discord);
    }
    Ok(target)
}

/// Says what serving a whole server means, and how to include the channels closed to the bot.
fn explain_reach(discord: &DiscordClient) {
    println!(
        "meolli serves every channel of the server that it can see. Whoever can read a channel \
         can read what sessions write there; only the allowed people are heard."
    );
    match discord.full_access() {
        Ok(None) => {}
        Ok(Some(url)) => println!(
            "Channels that are private to others stay closed to the bot. To open them too, make \
             it an administrator with this link.\n{url}"
        ),
        Err(error) => println!("Could not look up the bot's permissions ({error})."),
    }
}

/// Completes the look in Discord. meolli works without it, so a failure does not stop setup.
fn furnish(discord: &DiscordClient, own_server: bool) {
    for step in discord.furnish(own_server) {
        match step.result {
            Ok(true) => println!("Finished {}.", step.what),
            Ok(false) => {}
            Err(error) => println!(
                "Could not finish {} ({error}). Run the same command again later.",
                step.what
            ),
        }
    }
}

/// Pairs the local pager with the channel and installs the agent skill.
fn connect(target: &Target) -> Result<(), Box<dyn Error>> {
    let state = state_path()?;
    let _lock = lock_state(&state)?;
    let store = Store::open(&state)?;
    Bridge::open(&store, installed())?;
    let skill = crate::install::install()?;
    println!("Discord channel {} is ready.", target.link());
    println!(
        "Pager peer discord is paired. Skill installed at {}.",
        skill.display()
    );
    Ok(())
}

fn read_json<T: serde::de::DeserializeOwned>(file: &Path) -> Result<Option<T>, Box<dyn Error>> {
    match fs::read(file) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes).map_err(|error| {
            format!("invalid configuration at {} ({error})", file.display())
        })?)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invite() -> Setup {
        Setup::Invite {
            url: "https://discord.com/oauth2/authorize".into(),
            reason: None,
        }
    }

    #[test]
    fn setup_goes_on_once_the_invite_is_approved() {
        let target: Target = serde_json::from_value(serde_json::json!({
            "guild":"10","channel":"14","allowed_users":["12"]}))
        .unwrap();
        let mut answers = vec![
            Ok(Setup::Ready(target)),
            Err(DiscordError::Transport),
            Ok(invite()),
            Ok(invite()),
        ];
        let found = approved(
            || answers.pop().unwrap(),
            Duration::ZERO,
            Duration::from_secs(60),
        );
        assert!(matches!(found, Ok(Setup::Ready(_))));
        assert!(answers.is_empty());
    }

    #[test]
    fn setup_stops_when_nobody_approves() {
        let found = approved(|| Ok(invite()), Duration::ZERO, Duration::from_millis(5));
        assert!(matches!(found, Ok(Setup::Invite { .. })));
        let mut asked = false;
        let lost = approved(
            || {
                if std::mem::replace(&mut asked, true) {
                    Err(DiscordError::Transport)
                } else {
                    Ok(invite())
                }
            },
            Duration::ZERO,
            Duration::from_millis(5),
        );
        assert!(matches!(lost, Err(DiscordError::Transport)));
        let failed = approved(
            || Err(DiscordError::Transport),
            Duration::ZERO,
            Duration::from_secs(60),
        );
        assert!(
            matches!(failed, Err(DiscordError::Transport)),
            "nothing was asked for yet"
        );
    }
}
