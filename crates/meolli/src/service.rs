//! Installs a per-user service with the same settings as setup.

#[cfg(not(windows))]
mod systemd;
#[cfg(not(windows))]
pub(crate) use systemd::{Service, start};
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::{Service, start};

use std::error::Error;
use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

/// Long enough for a service that cannot start to fail its first checks.
const TRIAL: Duration = Duration::from_secs(5);
/// Settings the service has to share with the setup that created it.
const SHARED: [&str; 6] = [
    "PATH",
    "MEOLLI_CONFIG",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "PAGER_DB",
];

fn settings() -> Result<Vec<(&'static str, String)>, Box<dyn Error>> {
    SHARED
        .into_iter()
        .chain(cfg!(windows).then_some("HOME"))
        .filter_map(|name| Some((name, std::env::var_os(name)?)))
        .filter_map(|(name, value)| Some((name, portable(name, value).transpose()?)))
        .map(|(name, value)| {
            let value = value?
                .into_string()
                .map_err(|_value| format!("{name} is not valid UTF-8"))?;
            Ok((name, value))
        })
        .collect()
}

/// Makes a setting mean the same in the service, which runs in another directory.
///
/// Returns None for a value that counts as unset.
fn portable(name: &str, value: OsString) -> std::io::Result<Option<OsString>> {
    if name == "PATH" {
        return Ok(Some(value));
    }
    if value.is_empty() || name.starts_with("XDG_") && !Path::new(&value).is_absolute() {
        return Ok(None);
    }
    std::path::absolute(value).map(|path| Some(path.into_os_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_service_shares_settings_that_count_as_set() {
        let shared = |name, value: &str| portable(name, value.into()).unwrap();
        assert_eq!(shared("XDG_STATE_HOME", ""), None);
        assert_eq!(shared("XDG_STATE_HOME", "state"), None);
        let state = std::env::current_dir().unwrap().join("state");
        assert_eq!(
            shared("XDG_STATE_HOME", state.to_str().unwrap()),
            Some(state.into_os_string())
        );
        assert_eq!(shared("PAGER_DB", ""), None);
        let expected = std::env::current_dir().unwrap().join("pager.db");
        assert_eq!(shared("PAGER_DB", "pager.db"), Some(expected.into()));
        assert_eq!(shared("PATH", "bin:/bin"), Some("bin:/bin".into()));
    }
}
