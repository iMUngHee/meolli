//! Keeps `meolli discord serve` running as a systemd user service.

use std::error::Error;
use std::fmt::Write as _;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::{TRIAL, settings};

const UNIT: &str = "meolli.service";
const MARKER: &str = "# Managed by meolli discord setup.";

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
        let shared = settings()?;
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
