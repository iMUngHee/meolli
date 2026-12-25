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
    #[cfg(windows)]
    private_dir(dir)?;
    #[cfg(not(windows))]
    fs::create_dir_all(dir)?;
    let mut draft = tempfile::NamedTempFile::new_in(dir)?;
    #[cfg(windows)]
    check_private(draft.as_file(), "the temporary file")?;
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
    #[cfg(windows)]
    check_private(&file, what)?;
    let mut text = String::new();
    file.take(4097)
        .read_to_string(&mut text)
        .map_err(|_source| format!("cannot read {what}"))?;
    if text.len() > 4096 {
        return Err(format!("{what} is not a small file").into());
    }
    Ok(text)
}

/// Only set permissions on a directory we just created. A configured path
/// may already contain unrelated data.
#[cfg(windows)]
pub(crate) fn private_dir(dir: &Path) -> io::Result<()> {
    use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
    use windows_permissions::constants::{SeObjectType, SecurityInformation};
    use windows_permissions::{LocalBox, SecurityDescriptor, utilities, wrappers};

    const READ_CONTROL: u32 = 0x20000;
    const WRITE_DAC: u32 = 0x40000;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    if let Some(parent) = dir.parent() {
        fs::create_dir_all(parent)?;
    }
    let created = match fs::create_dir(dir) {
        Ok(()) => true,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => false,
        Err(error) => return Err(error),
    };
    let mut handle = fs::OpenOptions::new()
        .access_mode(if created {
            READ_CONTROL | WRITE_DAC
        } else {
            READ_CONTROL
        })
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(dir)?;
    let meta = handle.metadata()?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other(
            "expected a private directory, not a link or file",
        ));
    }
    if created {
        let user = utilities::current_process_sid()?;
        let sd: LocalBox<SecurityDescriptor> = format!("D:P(A;OICI;FA;;;{})", *user).parse()?;
        wrappers::SetSecurityInfo(
            &mut handle,
            SeObjectType::SE_FILE_OBJECT,
            SecurityInformation::Dacl | SecurityInformation::ProtectedDacl,
            None,
            None,
            sd.dacl(),
            None,
        )?;
    }
    check_private(&handle, "the meolli directory")
}

/// Check the open handle so a path replacement cannot substitute another ACL.
#[cfg(windows)]
pub(crate) fn check_private(file: &fs::File, what: &str) -> io::Result<()> {
    use windows_permissions::constants::{AceType, SeObjectType, SecurityInformation};
    use windows_permissions::{LocalBox, Sid, utilities, wrappers};

    let denied = || {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{what} should be accessible only by its owner"),
        )
    };
    let user = utilities::current_process_sid()?;
    let sd = wrappers::GetSecurityInfo(
        file,
        SeObjectType::SE_FILE_OBJECT,
        SecurityInformation::Owner | SecurityInformation::Dacl,
    )?;
    // Windows normally grants both of these principals access to user profiles.
    let system: LocalBox<Sid> = "S-1-5-18".parse()?;
    let admins: LocalBox<Sid> = "S-1-5-32-544".parse()?;
    let trusted = [&*user, &*system, &*admins];
    // windows-permissions 0.2 panics on a present but null DACL, which grants everyone access.
    if !trusted.contains(&sd.owner().ok_or_else(denied)?)
        || !sd.as_sddl()?.to_string_lossy().contains('(')
    {
        return Err(denied());
    }
    let acl = sd.dacl().ok_or_else(denied)?;
    for index in 0..acl.len() {
        let ace = acl.get_ace(index).ok_or_else(denied)?;
        if ace.ace_type() == AceType::ACCESS_DENIED_ACE_TYPE {
            continue;
        }
        if ace.ace_type() != AceType::ACCESS_ALLOWED_ACE_TYPE
            || !trusted.contains(&ace.sid().ok_or_else(denied)?)
        {
            return Err(denied());
        }
    }
    Ok(())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt as _;
    use windows_permissions::constants::{SeObjectType, SecurityInformation};
    use windows_permissions::{LocalBox, SecurityDescriptor, utilities, wrappers};

    #[test]
    fn private_files_and_locks_refuse_a_second_reader() {
        const READ_CONTROL_WRITE_DAC: u32 = 0x60000;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("private/sample");
        write_private(&path, b"first").unwrap();
        assert_eq!(read_token(&path).unwrap(), "first");
        drop(crate::runtime::lock_state(&path).unwrap());
        let user = utilities::current_process_sid().unwrap();
        let sd: LocalBox<SecurityDescriptor> = format!("D:P(A;;FA;;;{})(A;;FR;;;WD)", *user)
            .parse()
            .unwrap();
        let state = dir.path().join("state");
        private_dir(&state).unwrap();
        for item in [&path, &path.with_extension("lock"), &state] {
            let mut handle = fs::OpenOptions::new()
                .custom_flags(0x0200_0000)
                .access_mode(READ_CONTROL_WRITE_DAC)
                .open(item)
                .unwrap();
            wrappers::SetSecurityInfo(
                &mut handle,
                SeObjectType::SE_FILE_OBJECT,
                SecurityInformation::Dacl | SecurityInformation::ProtectedDacl,
                None,
                None,
                sd.dacl(),
                None,
            )
            .unwrap();
        }
        private_dir(&state).unwrap_err();
        let err = read_token(&path).unwrap_err().to_string();
        assert!(err.contains("only by its owner"), "{err}");
        crate::runtime::lock_state(&path).unwrap_err();
        write_private(&path, b"replacement").unwrap();
        assert_eq!(read_token(&path).unwrap(), "replacement");
    }
}
