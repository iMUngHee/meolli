//! Runs the opt-in post and edit commands in the configured private test channel.

use std::error::Error;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use meolli_a2ui::MessageProcessor;
use meolli_agent::{ResponsePart, check_body};
use meolli_discord::{DiscordClient, Snowflake, Target};
use meolli_discord_render::{
    DiscordCheck, MAX_NODES, RenderContext, SendMarker, processor, render_message,
    render_plain_text, retire, split_plain_text,
};
use serde_json::Value;

use crate::files::{Files, Version};
use crate::runtime::state_file;

pub(crate) fn post(body: &str) -> Result<(), Box<dyn Error>> {
    let mut state = processor();
    let parts = apply(&mut state, body)?;
    let destination = only_surface(&state)?;
    let surface = destination
        .map(|id| render(&state, id, marker()?, 0))
        .transpose()?;
    let last = parts
        .iter()
        .rposition(|part| matches!(part, ResponsePart::Payload(_)));
    let mut outgoing = Vec::new();
    for (index, part) in parts.into_iter().enumerate() {
        match part {
            ResponsePart::Text(text) => {
                for part in split_plain_text(text)? {
                    outgoing.push((None, render_plain_text(part, marker()?)));
                }
            }
            ResponsePart::Payload(_) if last == Some(index) => {
                if let Some(message) = &surface {
                    outgoing.push((destination, message.clone()));
                }
            }
            ResponsePart::Payload(_) => {}
        }
    }
    if outgoing.is_empty() {
        return Err("the response contains no message to post".into());
    }
    let client = configured_client()?;
    let files = Files::beside(&state_file()?);
    for (id, message) in outgoing {
        let version = Version::first(&files, &message);
        let receipt = client.post((&version.body, &version.files))?;
        if let Some(id) = id {
            println!("surface {id} {}", receipt.id);
        } else {
            println!("text {}", receipt.id);
        }
    }
    Ok(())
}

pub(crate) fn edit(
    message_id: Snowflake,
    body: &str,
    previous: &[PathBuf],
) -> Result<(), Box<dyn Error>> {
    let mut state = processor();
    for file in previous {
        let prior = crate::read_body(Some(file))?;
        apply(&mut state, &prior)?;
    }
    let surface = only_surface(&state)?
        .ok_or("earlier bodies must define the surface to edit")?
        .to_owned();
    apply(&mut state, body)?;
    let after = only_surface(&state)?;
    if after.is_some_and(|id| id != surface) {
        return Err("the edit cannot replace the surface with a different surface".into());
    }
    let client = configured_client()?;
    let existing = client.editable(message_id)?;
    let receipt = match after {
        Some(id) => {
            let marker =
                SendMarker::new(existing.marker()).ok_or("the message has no valid send marker")?;
            let revision = u64::try_from(previous.len())?;
            let message = render(&state, id, marker, revision)?;
            // The files go up again, because the message does not tell which addresses they
            // came from.
            let version = Version::first(&Files::beside(&state_file()?), &message);
            client.edit(&existing, (&version.body, &version.files))?
        }
        None => client.edit(&existing, &retire(existing.body()))?,
    };
    let kind = if after.is_some() {
        "surface"
    } else {
        "retired"
    };
    println!("{kind} {surface} {}", receipt.id);
    Ok(())
}

fn apply<'a>(
    state: &mut MessageProcessor<DiscordCheck>,
    body: &'a str,
) -> Result<Vec<ResponsePart<'a>>, Box<dyn Error>> {
    let parts = check_body(body)?;
    Files::beside(&state_file()?).check(&parts)?;
    for part in &parts {
        if let ResponsePart::Payload(payload) = part {
            for message in payload.messages() {
                state.process(message).map_err(|failure| failure.error)?;
            }
        }
    }
    Ok(parts)
}

fn only_surface(state: &MessageProcessor<DiscordCheck>) -> Result<Option<&str>, Box<dyn Error>> {
    if state.surfaces().len() > 1 {
        return Err("the manual Discord command accepts one surface per body".into());
    }
    Ok(state.surfaces().keys().next().map(String::as_str))
}

fn render(
    state: &MessageProcessor<DiscordCheck>,
    surface: &str,
    marker: SendMarker,
    revision: u64,
) -> Result<Value, Box<dyn Error>> {
    let view = state
        .view(surface)
        .ok_or("there is no known surface to render")?;
    Ok(render_message(
        &view.resolve(MAX_NODES)?,
        &RenderContext { marker, revision },
    )
    .ok_or("the surface needs a Message root before it can be posted")?
    .body)
}

fn marker() -> Result<SendMarker, Box<dyn Error>> {
    let mut bytes = [0; 4];
    getrandom::fill(&mut bytes).map_err(|_source| "could not generate a send marker")?;
    let id = (u32::from_le_bytes(bytes) & 0x7fff_ffff).max(1);
    Ok(SendMarker::new(id).expect("a nonzero 31-bit value is a send marker"))
}

pub(crate) fn configured_client() -> Result<DiscordClient, Box<dyn Error>> {
    let (target, token) = configuration()?;
    Ok(DiscordClient::new(target, &token)?)
}

pub(crate) fn configuration() -> Result<(Target, String), Box<dyn Error>> {
    let (config, token) = configuration_paths()?;
    let target: Target = serde_json::from_slice(&fs::read(config)?)
        .map_err(|_source| "invalid Discord configuration")?;
    Ok((target, read_token(&token)?))
}

pub(crate) fn configuration_paths() -> Result<(PathBuf, PathBuf), Box<dyn Error>> {
    let config_dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or(crate::home()?.join(".config"))
        .join("meolli");
    let config = std::env::var_os("MEOLLI_CONFIG")
        .map_or_else(|| config_dir.join("config.json"), PathBuf::from);
    Ok((config, config_dir.join("token")))
}

pub(crate) fn write_private(file: &Path, contents: &[u8]) -> io::Result<()> {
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

pub(crate) fn read_token(path: &Path) -> Result<String, Box<dyn Error>> {
    read_private(path, "the Discord bot token file")
}

/// Reads a small file that only its owner may open. The errors name it as `what`.
pub(crate) fn read_private(path: &Path, what: &str) -> Result<String, Box<dyn Error>> {
    let file = fs::File::open(path).map_err(|_source| format!("cannot open {what}"))?;
    let metadata = file
        .metadata()
        .map_err(|_source| format!("cannot inspect {what}"))?;
    if !metadata.is_file() || metadata.len() > 4096 {
        return Err(format!("{what} is not a small file").into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(format!("{what} should be readable only by its owner").into());
        }
    }
    let mut text = String::new();
    file.take(4097)
        .read_to_string(&mut text)
        .map_err(|_source| format!("cannot read {what}"))?;
    if text.len() > 4096 {
        return Err(format!("{what} is not a small file").into());
    }
    Ok(text)
}
