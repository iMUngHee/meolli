//! Input, configuration and transport wiring for the meolli commands.

mod approval;
mod files;
mod install;
mod live;
mod runtime;
mod server;
mod service;
mod setup;
mod streams;
mod visible;
mod web_settings;

use std::error::Error;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use clap::{Parser, Subcommand};
use files::Files;
use meolli_a2ui::A2uiError;
use meolli_agent::{check_body, discord_schema, error_notice, local_error};
use streams::Streams;

const MAX_BODY: usize = 64 * 1024;

#[derive(Debug, Parser)]
#[command(version, about = "Compose and send interactive Discord surfaces")]
struct Arguments {
    #[command(subcommand)]
    command: App,
}

#[derive(Debug, Subcommand)]
enum App {
    /// Check a response from a file or standard input.
    Check { file: Option<PathBuf> },
    /// Check a response and send it to a pager address.
    Send {
        address: String,
        #[arg(allow_hyphen_values = true)]
        body: Option<String>,
    },
    /// Ask on Discord whether one command may run, with a button for yes and one for no.
    ///
    /// The command comes from standard input. The card shows it letter for letter, and the press
    /// brings the session `meolli action "approve"` or `"decline"` with the same letters.
    Approve {
        /// Where to ask. `user@discord` is the conversation where the owner last wrote.
        address: String,
        /// What the command changes, such as `owner/repository`.
        #[arg(long, allow_hyphen_values = true)]
        target: String,
        /// The folder it runs in, this one unless given.
        #[arg(long)]
        folder: Option<String>,
        /// What is lost and why it is needed, in the person's language.
        #[arg(long, allow_hyphen_values = true)]
        note: String,
    },
    /// Print the JSON schema of components, such as `Container Modal Label`.
    ///
    /// The last part of a `$ref` in a printed schema is a name too, such as `Action`.
    Schema {
        #[arg(required = true)]
        names: Vec<String>,
    },
    /// Copy files for a surface to show, and print the address of each.
    ///
    /// The address goes into the url of a File, Thumbnail or `MediaGallery` item. A file holds at
    /// most 20 MiB. Whoever can write to a session here can show a copy whose address they
    /// know. A copy is deleted when it is 7 days old and no surface refers to it.
    Attach {
        #[arg(required = true)]
        files: Vec<PathBuf>,
    },
    /// Pass standard input on, and let the app of a web view follow its lines.
    ///
    /// Use it behind a command, as in `cargo test 2>&1 | meolli stream tests`. A `WebView` with
    /// this name in `stream` gets the lines. Every start of a stream replaces the one before.
    /// It keeps 8 MiB.
    Stream { name: String },
    /// Install the skill that teaches agents how to compose a Discord surface.
    Skill {
        #[command(subcommand)]
        command: Skill,
    },
    /// Run and manage the configured Discord connection.
    Discord {
        #[command(subcommand)]
        command: Discord,
    },
}

#[derive(Debug, Subcommand)]
enum Skill {
    /// Install the generated skill for Claude Code and Codex.
    Install,
}

#[derive(Debug, Subcommand)]
enum Discord {
    /// Set up the bot, private channel, pager connection, agent skill and background service.
    Setup(setup::Arguments),
    /// Run Discord events, interactions and durable recovery.
    Serve {
        #[arg(long)]
        seed: Option<PathBuf>,
        #[arg(long, requires = "seed")]
        place: Option<meolli_discord::Snowflake>,
        /// Pager alias that owns the seeded surface.
        #[arg(long, requires = "seed")]
        agent: Option<String>,
    },
    /// Start a thread under a message in the home channel or another served one.
    Thread {
        message_id: meolli_discord::Snowflake,
        name: String,
        #[arg(long)]
        place: Option<meolli_discord::Snowflake>,
    },
    /// Delete a message in a served place.
    Delete {
        message_id: meolli_discord::Snowflake,
        #[arg(long)]
        place: Option<meolli_discord::Snowflake>,
    },
    /// Show the apps of `WebView`s through your Cloudflare Worker at this host name.
    ///
    /// Prints the public key that the Worker needs as `LINK_PUBLIC`. Restart the service
    /// afterwards.
    Web { host: String },
    /// List the server's channels with their addresses.
    Channels,
    /// Create a channel, or find the one of that name.
    Channel(server::Channel),
    /// Send one request of Discord's REST API, limited to this server.
    ///
    /// The path starts after the version, as in /guilds/<id>/roles. Tokens are left out of the
    /// answer.
    Api {
        method: String,
        path: String,
        /// The JSON body, or - to read it from standard input.
        body: Option<String>,
    },
    /// Post the body to the private test channel.
    Post { file: Option<PathBuf> },
    /// Edit a surface using its preceding bodies in chronological order.
    Edit {
        message_id: meolli_discord::Snowflake,
        file: Option<PathBuf>,
        #[arg(long, required = true)]
        previous: Vec<PathBuf>,
    },
}

fn main() -> ExitCode {
    match run(Arguments::parse().command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let notice = error
                .downcast_ref::<A2uiError>()
                .map_or_else(|| local_error(None, &error.to_string()), error_notice);
            eprintln!("{notice}");
            ExitCode::FAILURE
        }
    }
}

fn run(app: App) -> Result<(), Box<dyn Error>> {
    match app {
        App::Check { file } => {
            check(&read_body(file.as_deref())?)?;
        }
        App::Schema { names } => print!("{}", discord_schema(&names)?),
        App::Attach { files } => {
            let copies = Files::beside(&runtime::state_path()?);
            for file in files {
                println!("{}", copies.attach(&file)?);
            }
        }
        App::Stream { name } => {
            Streams::beside(&runtime::state_path()?).write(
                &name,
                io::stdin().lock(),
                io::stdout(),
            )?;
        }
        App::Send { address, body } => {
            let body = match body {
                Some(body) => body,
                None => read_body(None)?,
            };
            send(&address, &body)?;
        }
        App::Approve {
            address,
            target,
            folder,
            note,
        } => {
            if address.strip_suffix("@discord").is_none_or(str::is_empty) {
                return Err("a card needs a Discord address, such as user@discord".into());
            }
            let folder = match folder {
                Some(folder) => folder,
                None => std::env::current_dir()?.display().to_string(),
            };
            if !(Path::new(&folder).is_absolute() && Path::new(&folder).is_dir()) {
                return Err("the folder must be the whole path of a folder here".into());
            }
            let command = read_body(None)?;
            let request = approval::Request {
                command: command.trim(),
                target: &target,
                folder: &folder,
                note: &note,
            };
            let id = approval::new_id()?;
            send(&address, &request.card(&id)?)?;
            println!("{}", approval::next(&id));
        }
        App::Skill {
            command: Skill::Install,
        } => {
            let installed = install::install()?;
            println!("{}", installed.display());
        }
        App::Discord { command } => discord(command)?,
    }
    Ok(())
}

fn discord(command: Discord) -> Result<(), Box<dyn Error>> {
    match command {
        Discord::Setup(options) => setup::run(options)?,
        Discord::Serve { seed, place, agent } => {
            runtime::serve(seed.as_deref(), place, agent.as_deref())?;
        }
        Discord::Thread {
            message_id,
            name,
            place,
        } => {
            let (target, token) = live::configuration()?;
            let client = meolli_discord::DiscordClient::new(target, &token)?;
            let place = place.unwrap_or_else(|| client.home_channel());
            println!("{}", client.create_thread(place, message_id, &name, 1440)?);
        }
        Discord::Delete { message_id, place } => {
            let (target, token) = live::configuration()?;
            let client = meolli_discord::DiscordClient::new(target, &token)?;
            client.delete_message(place.unwrap_or_else(|| client.home_channel()), message_id)?;
        }
        Discord::Web { host } => println!("{}", web_settings::save(&host)?),
        Discord::Channels => server::channels()?,
        Discord::Channel(wanted) => server::channel(&wanted)?,
        Discord::Api { method, path, body } => {
            let body = match body.as_deref() {
                Some("-") => Some(read_request()?),
                _ => body,
            };
            server::api(&method, &path, body.as_deref())?;
        }
        Discord::Post { file } => {
            live::post(&read_body(file.as_deref())?)?;
        }
        Discord::Edit {
            message_id,
            file,
            previous,
        } => {
            live::edit(message_id, &read_body(file.as_deref())?, &previous)?;
        }
    }
    Ok(())
}

fn send(address: &str, body: &str) -> Result<(), Box<dyn Error>> {
    if address.is_empty() || address.starts_with('-') {
        return Err("invalid pager address".into());
    }
    check(bounded_body(body)?)?;
    let sent = Command::new("pager")
        .args(["send", "--", address, body])
        .status()?;
    if !sent.success() {
        return Err(format!("pager send failed ({sent})").into());
    }
    Ok(())
}

fn check(body: &str) -> Result<(), Box<dyn Error>> {
    let parts = check_body(body)?;
    Files::beside(&runtime::state_file()?).check(&parts)?;
    Ok(())
}

fn read_body(path: Option<&Path>) -> Result<String, Box<dyn Error>> {
    let mut body = String::new();
    let limit = u64::try_from(MAX_BODY + 1).expect("the body limit fits in u64");
    match path {
        Some(path) if path != Path::new("-") => {
            File::open(path)?.take(limit).read_to_string(&mut body)?;
        }
        _ => {
            io::stdin().lock().take(limit).read_to_string(&mut body)?;
        }
    }
    bounded_body(&body)?;
    Ok(body)
}

/// Reads a request body, which may hold an image and is not bound by pager's limit.
fn read_request() -> Result<String, Box<dyn Error>> {
    const MAX: u64 = 16 * 1024 * 1024;
    let mut body = String::new();
    io::stdin().lock().take(MAX + 1).read_to_string(&mut body)?;
    if body.len() as u64 > MAX {
        return Err("the request body exceeds 16 MiB".into());
    }
    Ok(body)
}

fn bounded_body(body: &str) -> Result<&str, Box<dyn Error>> {
    if body.len() > MAX_BODY {
        return Err(format!("the response exceeds the {MAX_BODY}-byte pager limit").into());
    }
    if body.contains('\0') {
        return Err("the response contains a NUL character".into());
    }
    Ok(body)
}

fn home() -> Result<PathBuf, Box<dyn Error>> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| "cannot find the user home directory".into())
}
