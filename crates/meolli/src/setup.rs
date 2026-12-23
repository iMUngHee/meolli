//! Saves verified Discord setup and connects the local pager peer and skill.

use std::error::Error;
use std::fs;
use std::io::{self, ErrorKind, Read, Write};
use std::path::Path;

use clap::Args;
use meolli_discord::{Setup, SetupTarget, Snowflake, Target};
use meolli_store::Store;
use serde_json::Value;

use crate::live::{configuration_paths, read_token};
use crate::runtime::relay::{Bridge, installed, valid_alias};
use crate::runtime::{lock_state, state_path};

#[derive(Debug, Args)]
pub(crate) struct Arguments {
    /// Discord server ID for the first installation.
    #[arg(long)]
    guild: Option<Snowflake>,
    /// Pager alias that receives new conversations.
    #[arg(long)]
    agent: Option<String>,
    /// Additional Discord member ID allowed in the private channel.
    #[arg(long = "allow-user")]
    allowed_users: Vec<Snowflake>,
    /// Read an initial bot token from standard input.
    #[arg(long)]
    token_stdin: bool,
    /// Retry an unresolved create after checking the server for the original channel.
    #[arg(long)]
    retry_channel_create: bool,
}

pub(crate) fn run(args: Arguments) -> Result<(), Box<dyn Error>> {
    let state = state_path()?;
    let _lock = lock_state(&state)?;
    let (config, token_path) = configuration_paths()?;
    let pending = config.with_extension("setup-pending");
    let pending_intent: Option<Value> = read_json(&pending)?;
    let saved: Option<Target> = read_json(&config)?;
    let alias = args
        .agent
        .as_deref()
        .or_else(|| saved.as_ref().and_then(Target::default_agent));
    if !alias.is_some_and(valid_alias) {
        return Err("pass --agent with a valid pager alias".into());
    }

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
        default_agent: args.agent,
        allowed_users: args.allowed_users,
    };
    let target = match Setup::inspect(&token, saved, requested)? {
        Setup::Invite { url, reason } => {
            if let Some(reason) = reason {
                println!("{reason}");
            }
            println!(
                "Approve the Discord bot installation, then rerun this command without --token-stdin.\n{url}"
            );
            return Ok(());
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
    let store = Store::open(&state)?;
    let alias = target.default_agent().ok_or("missing pager alias")?;
    Bridge::open(&store, installed(), alias)?;
    let skill = crate::install::install()?;
    println!("Discord channel {} is ready.", target.channel_id());
    println!(
        "Pager peer discord is paired. Skill installed at {}.",
        skill.display()
    );
    println!("Run meolli discord serve to start the connection.");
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

fn write_private(file: &Path, contents: &[u8]) -> io::Result<()> {
    let dir = file
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let mut draft = tempfile::NamedTempFile::new_in(dir)?;
    draft.write_all(contents)?;
    draft.as_file().sync_all()?;
    draft.persist(file)?;
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}
