//! Where the Worker for web views is, and the identity by which it knows this computer. Both are
//! saved once beside the Discord settings.

use std::error::Error;
use std::path::PathBuf;

use meolli_web::{Identity, LinkConfig};
use serde::{Deserialize, Serialize};

use crate::live::{configuration_paths, read_private, write_private};

const WHAT: &str = "the web view's settings file";

#[derive(Serialize, Deserialize)]
struct Settings {
    host: String,
    /// The private half. The Worker is given the public one.
    identity: String,
}

/// The saved Worker, or None before `meolli discord web`.
pub(crate) fn read() -> Result<Option<LinkConfig>, Box<dyn Error>> {
    let Some(settings) = load()? else {
        return Ok(None);
    };
    let identity = Identity::from_text(&settings.identity)?;
    Ok(Some(LinkConfig::new(&settings.host, identity)?))
}

/// Saves the Worker's host name and returns the public half that the Worker needs. An existing
/// identity stays, so that the Worker goes on knowing this computer.
pub(crate) fn save(host: &str) -> Result<String, Box<dyn Error>> {
    let identity = match load()? {
        Some(settings) => Identity::from_text(&settings.identity)?,
        None => Identity::generate()?,
    };
    let private = identity.to_text();
    let public = identity.public();
    LinkConfig::new(host, identity)?;
    let settings = Settings {
        host: host.to_owned(),
        identity: private.as_str().to_owned(),
    };
    write_private(&path()?, &serde_json::to_vec_pretty(&settings)?)?;
    Ok(public)
}

fn load() -> Result<Option<Settings>, Box<dyn Error>> {
    let path = path()?;
    if !path.try_exists()? {
        return Ok(None);
    }
    let settings = serde_json::from_str(&read_private(&path, WHAT)?)
        .map_err(|_source| format!("invalid content in {WHAT}"))?;
    Ok(Some(settings))
}

fn path() -> Result<PathBuf, Box<dyn Error>> {
    Ok(configuration_paths()?.1.with_file_name("web.json"))
}
