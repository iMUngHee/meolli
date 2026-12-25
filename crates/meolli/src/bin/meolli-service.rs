//! Console-free Task Scheduler action. Its working directory holds the private service settings.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("meolli-service is only used by Task Scheduler on Windows");
    std::process::ExitCode::FAILURE
}

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::fs::{self, OpenOptions};
    use std::io::Write as _;
    use std::os::windows::process::CommandExt as _;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const INITIAL: Duration = Duration::from_secs(5);
    const LIMIT: Duration = Duration::from_secs(600);
    let program = std::env::current_exe()?.with_file_name("meolli.exe");
    let settings: Vec<(String, String)> = serde_json::from_slice(&fs::read("service.json")?)?;
    let mut delay = INITIAL;
    loop {
        if fs::metadata("service.log").is_ok_and(|meta| meta.len() > 8 * 1024 * 1024) {
            fs::rename("service.log", "service.log.old")?;
        }
        let mut log = OpenOptions::new()
            .create(true)
            .append(true)
            .open("service.log")?;
        let started = Instant::now();
        let mut command = Command::new(&program);
        Command::envs(
            &mut command,
            settings.iter().map(|(key, value)| (key, value)),
        );
        Command::env(&mut command, "MEOLLI_SERVICE_STDIN", "1");
        let child = command
            .args(["discord", "serve"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(log.try_clone()?)
            .stderr(log.try_clone()?)
            .spawn();
        match child {
            Ok(mut process) => {
                // wait() closes stdin unless we keep the writer. Stopping this launcher
                // then sends EOF to the worker.
                let _writer = process.stdin.take();
                let status = process.wait()?;
                if status.success() {
                    return Ok(());
                }
                writeln!(log, "meolli exited with {status}")?;
            }
            Err(error) => writeln!(log, "could not launch meolli: {error}")?,
        }
        if started.elapsed() >= LIMIT {
            delay = INITIAL;
        }
        writeln!(log, "restarting in {}s", delay.as_secs())?;
        std::thread::sleep(delay);
        delay = (delay * 2).min(LIMIT);
    }
}
