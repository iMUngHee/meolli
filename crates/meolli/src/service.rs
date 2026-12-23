//! Keeps `meolli discord serve` running as a systemd user service.

use std::error::Error;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

const UNIT: &str = "meolli.service";
const MARKER: &str = "# Managed by meolli discord setup.";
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

pub(crate) struct Service {
    path: PathBuf,
    program: PathBuf,
}

impl Service {
    /// Returns None on a system without a systemd user manager.
    ///
    /// Fails when a unit of the same name belongs to someone else.
    pub(crate) fn find() -> Result<Option<Self>, Box<dyn Error>> {
        if !cfg!(target_os = "linux") || !systemctl(&["show-environment"]) {
            return Ok(None);
        }
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or(crate::home()?.join(".config"));
        let path = config.join("systemd/user").join(UNIT);
        check_owned(&path)?;
        // Read before setup waits, because the path is lost when the file is replaced meanwhile.
        let program = std::env::current_exe()?;
        Ok(Some(Self { path, program }))
    }

    /// Stops the service, which holds the state that setup changes. Returns whether it ran.
    pub(crate) fn stop(&self) -> Result<bool, Box<dyn Error>> {
        // A service that waits for its next restart is neither active nor inactive.
        let ran =
            self.path.try_exists()? && !matches!(active_state()?.as_str(), "inactive" | "failed");
        if ran && !systemctl(&["stop", UNIT]) {
            return Err("could not stop the running meolli service".into());
        }
        Ok(ran)
    }

    /// Writes the unit, starts it and has it start at every login.
    pub(crate) fn install(&self) -> Result<(), Box<dyn Error>> {
        let shared = SHARED
            .into_iter()
            .filter_map(|name| Some((name, std::env::var_os(name)?)))
            .filter_map(|(name, value)| Some((name, portable(name, value).transpose()?)))
            .map(|(name, value)| {
                let value = value?
                    .into_string()
                    .map_err(|_value| format!("{name} is not valid UTF-8"))?;
                Ok((name, value))
            })
            .collect::<Result<Vec<_>, Box<dyn Error>>>()?;
        let program = self
            .program
            .to_str()
            .ok_or("the program path is not UTF-8")?;
        let unit = render(program, &shared)?;
        check_owned(&self.path)?;
        crate::live::write_private(&self.path, unit.as_bytes())?;
        if !systemctl(&["daemon-reload"]) || !systemctl(&["enable", UNIT]) {
            return Err("systemd refused the meolli service".into());
        }
        start()
    }
}

/// Starts the installed service and checks that it stays up.
pub(crate) fn start() -> Result<(), Box<dyn Error>> {
    if systemctl(&["restart", UNIT]) {
        std::thread::sleep(TRIAL);
        if systemctl(&["is-active", UNIT]) {
            return Ok(());
        }
    }
    Err(format!("the meolli service does not run; see journalctl --user -u {UNIT}").into())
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

fn systemctl(args: &[&str]) -> bool {
    Command::new("systemctl")
        .arg("--user")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn active_state() -> Result<String, Box<dyn Error>> {
    let shown = Command::new("systemctl")
        .args(["--user", "show", "--property=ActiveState", "--value", UNIT])
        .stdin(Stdio::null())
        .output()?;
    Ok(String::from_utf8(shown.stdout)?.trim().to_owned())
}

fn check_owned(path: &Path) -> Result<(), Box<dyn Error>> {
    match fs::read_to_string(path) {
        Ok(unit) if unit.lines().next() == Some(MARKER) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(format!(
            "{} was not written by meolli; move it or pass --no-service",
            path.display()
        )
        .into()),
        Err(error) => Err(error.into()),
    }
}

fn render(program: &str, shared: &[(&str, String)]) -> Result<String, Box<dyn Error>> {
    let mut environment = String::new();
    for (name, value) in shared {
        let entry = quote(&format!("{name}={value}"))?;
        writeln!(environment, "Environment={entry}")?;
    }
    let program = quote(program)?;
    Ok(format!(
        "{MARKER}
[Unit]
Description=meolli Discord connection
StartLimitIntervalSec=0

[Service]
ExecStart={program} discord serve
{environment}KillSignal=SIGINT
Restart=on-failure
RestartSec=5
RestartSteps=6
RestartMaxDelaySec=600

[Install]
WantedBy=default.target
"
    ))
}

fn quote(text: &str) -> Result<String, Box<dyn Error>> {
    if text.chars().any(char::is_control) {
        return Err("a path or setting for the service contains a control character".into());
    }
    let text = text
        .replace('\\', r"\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    Ok(format!("\"{text}\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unit_quotes_what_systemd_would_expand() {
        let shared = [("PATH", r#"/a b:/50%:/$c:/"d"\"#.to_owned())];
        let unit = render("/opt/$x/100% me/meolli", &shared).unwrap();
        assert!(unit.starts_with(MARKER));
        assert!(unit.contains("\nExecStart=\"/opt/$x/100%% me/meolli\" discord serve\n"));
        assert!(unit.contains(concat!(
            "\nEnvironment=",
            r#""PATH=/a b:/50%%:/$c:/\"d\"\\""#,
            "\n"
        )));
        render("/opt/a\nExecStart=/bin/other", &[]).unwrap_err();
    }

    #[test]
    fn the_service_shares_settings_that_count_as_set() {
        let shared = |name, value: &str| portable(name, value.into()).unwrap();
        assert_eq!(shared("XDG_STATE_HOME", ""), None);
        assert_eq!(shared("XDG_STATE_HOME", "state"), None);
        assert_eq!(shared("XDG_STATE_HOME", "/state"), Some("/state".into()));
        assert_eq!(shared("PAGER_DB", ""), None);
        let expected = std::env::current_dir().unwrap().join("pager.db");
        assert_eq!(shared("PAGER_DB", "pager.db"), Some(expected.into()));
        assert_eq!(shared("PATH", "bin:/bin"), Some("bin:/bin".into()));
    }

    #[test]
    fn only_a_managed_unit_may_be_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(UNIT);
        check_owned(&path).unwrap();
        fs::write(&path, render("/opt/meolli", &[]).unwrap()).unwrap();
        check_owned(&path).unwrap();
        fs::write(&path, "[Service]\nExecStart=/opt/other\n").unwrap();
        let refused = check_owned(&path).unwrap_err().to_string();
        assert!(refused.contains("--no-service"));
    }
}
