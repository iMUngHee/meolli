//! Task Scheduler owns the console-free launcher. Stopping it closes the worker's input.

use std::error::Error;
use std::fs::{File, TryLockError};
use std::io::ErrorKind;
use std::os::windows::process::CommandExt as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::runtime::state_path;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

pub(crate) struct Service {
    program: PathBuf,
    state: PathBuf,
}

impl Service {
    pub(crate) fn find() -> Result<Option<Self>> {
        let program = std::env::current_exe()?.with_file_name("meolli-service.exe");
        if !program.is_file() {
            return Err("install meolli-service.exe beside meolli.exe or pass --no-service".into());
        }
        let service = Self {
            program,
            state: state_path()?,
        };
        service.task("check")?;
        Ok(Some(service))
    }

    fn task(&self, operation: &str) -> Result<bool> {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let root = std::env::var_os("SystemRoot").ok_or("missing SystemRoot")?;
        let mut command = Command::new(
            PathBuf::from(root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
        );
        Command::env(&mut command, "MEOLLI_OPERATION", operation);
        Command::env(&mut command, "MEOLLI_LAUNCHER", &self.program);
        Command::env(
            &mut command,
            "MEOLLI_DIRECTORY",
            self.state.parent().ok_or("missing state directory")?,
        );
        let output = command
            .creation_flags(CREATE_NO_WINDOW)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                include_str!("task.ps1"),
            ])
            .stdin(Stdio::null())
            .output()?;
        if !output.status.success() {
            return Err(format!(
                "Task Scheduler {operation} failed: {} (or pass --no-service)",
                String::from_utf8_lossy(&output.stderr).trim()
            )
            .into());
        }
        Ok(output.stdout.trim_ascii() == b"running")
    }

    pub(crate) fn stop(&self) -> Result<bool> {
        let ran = self.task("stop")?;
        let started = Instant::now();
        while ran && self.busy()? {
            if started.elapsed() > Duration::from_secs(90) {
                return Err("the meolli worker has not released the state lock".into());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        Ok(ran)
    }

    fn busy(&self) -> Result<bool> {
        let file = match File::options()
            .read(true)
            .write(true)
            .open(self.state.with_extension("lock"))
        {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        match file.try_lock() {
            Ok(()) => Ok(false),
            Err(TryLockError::WouldBlock) => Ok(true),
            Err(TryLockError::Error(error)) => Err(error.into()),
        }
    }

    pub(crate) fn install(&self) -> Result<()> {
        let settings = serde_json::to_vec(&super::settings()?)?;
        crate::live::write_private(&self.state.with_file_name("service.json"), &settings)?;
        self.task("install")?;
        self.start()
    }

    fn start(&self) -> Result<()> {
        self.task("start")?;
        std::thread::sleep(super::TRIAL);
        if self.task("check")? && self.busy()? {
            return Ok(());
        }
        Err(format!(
            "the meolli service did not start; see {}",
            self.state.with_file_name("service.log").display()
        )
        .into())
    }
}

pub(crate) fn start() -> Result<()> {
    Service::find()?.ok_or("service unavailable")?.start()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_worker_must_release_its_lock_before_setup() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("private/discord.sqlite");
        crate::live::private_dir(state.parent().unwrap()).unwrap();
        let service = Service {
            program: dir.path().join("launcher.exe"),
            state,
        };
        assert!(!service.busy().unwrap());
        let lock = crate::runtime::lock_state(&service.state).unwrap();
        assert!(service.busy().unwrap());
        drop(lock);
        assert!(!service.busy().unwrap());
    }
}
