//! Stand-in for pager that keeps its queues in files next to the database path.
//!
//! `outbox` holds the lines for Discord, `inbox` the lines meolli imported, `acks` the results
//! it returned and `agents` the aliases that exist. `roster` holds the sessions `who` lists,
//! each with its state and perhaps its directory; without it, every alias is a live session.
//! `delay` slows every command down.
//!
//! It stands in for `gaebu board` too, which prints the file `board`. With `--wait` it answers
//! when that file no longer holds the token, or says `unchanged`. A file `old-gaebu` makes it
//! refuse the options that follow the board, and `stuck-gaebu` keeps it from answering. Each
//! such `unchanged` adds a line to `quiet`.
//!
//! As `claude agents` it prints the file `activity`, or no session without it.

use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::process;
use std::thread;
use std::time::{Duration, Instant};

const PAGER: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn load(dir: &Path, name: &str) -> String {
    fs::read_to_string(dir.join(name)).unwrap_or_default()
}

fn append(dir: &Path, name: &str, line: &str) {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(name))
        .unwrap();
    file.write_all(format!("{line}\n").as_bytes()).unwrap();
}

/// The text after `"key":`, up to the end of its number or string.
fn field<'a>(line: &'a str, key: &str) -> &'a str {
    let pattern = format!("\"{key}\":");
    let rest = &line[line.find(&pattern).unwrap() + pattern.len()..];
    match rest.strip_prefix('"') {
        Some(text) => text.split('"').next().unwrap(),
        None => rest.split([',', '}']).next().unwrap(),
    }
}

fn object<'a>(line: &'a str, key: &str) -> &'a str {
    let pattern = format!("\"{key}\":{{");
    line[line.find(&pattern).unwrap() + pattern.len() - 1..]
        .split_inclusive('}')
        .next()
        .unwrap()
}

fn pending(dir: &Path) -> Vec<String> {
    let acks = load(dir, "acks").lines().count();
    let outbox = load(dir, "outbox");
    outbox.lines().skip(acks).map(str::to_owned).collect()
}

fn lines() -> Vec<String> {
    let mut text = String::new();
    io::stdin().read_to_string(&mut text).unwrap();
    text.lines().map(str::to_owned).collect()
}

fn import(dir: &Path) {
    let agents = load(dir, "agents");
    for line in lines() {
        let known = agents.lines().any(|alias| alias == field(&line, "to"));
        append(dir, if known { "inbox" } else { "bounced" }, &line);
        let (status, reason) = if known {
            ("imported", "")
        } else {
            ("rejected", "no such alias")
        };
        println!(
            r#"{{"v":1,"kind":"result","store":"{PAGER}","max_v":2,"link":{},"origin_id":{},"status":"{status}","reason":"{reason}"}}"#,
            object(&line, "link"),
            field(object(&line, "origin"), "id"),
        );
    }
}

fn who(dir: &Path, json: bool) {
    let mut sessions = load(dir, "roster");
    if sessions.is_empty() {
        for alias in load(dir, "agents").lines() {
            sessions.push_str(&format!("{alias} live\n"));
        }
    }
    if json {
        let rows: Vec<_> = sessions.lines().map(|line| {
            let mut fields = line.split(' ');
            let name = fields.next().unwrap();
            let presence = match fields.next().unwrap() {
                "live" => "available",
                other => other,
            };
            let root = fields.next().unwrap_or("/work/project");
            let id = fields.next().unwrap_or(name);
            let tool = fields.next().unwrap_or("claude");
            let thread = fields.next().unwrap_or("unknown");
            format!(r#"{{"name":{name:?},"tool":{tool:?},"thread":{thread:?},"session":{id:?},"root":{root:?},"presence":{presence:?}}}"#)
        }).collect();
        println!(r#"{{"sessions":[{}]}}"#, rows.join(","));
        return;
    }
    let wide = sessions.lines().map(|line| line.len()).max().unwrap_or(0) + 2;
    if sessions.is_empty() {
        println!("no recent or confirmed available sessions");
    } else {
        println!("{:wide$}{:8}{:20}{:9}{:10}THREAD", "NAME", "TOOL", "ROOT", "HOST", "LAST");
    }
    for session in sessions.lines() {
        let mut fields = session.split(' ');
        let (name, host) = (fields.next().unwrap(), fields.next().unwrap());
        let root = fields.next().unwrap_or("/work/project");
        println!("{name:wide$}{:8}{root:20}{host:9}{:10}idle", "claude", "just now");
    }
    println!("\npeers: discord (no relay seen) — address their sessions as name@peer");
}

fn wait(dir: &Path, limit: &str) {
    let limit = limit.strip_suffix("ms").unwrap().parse().unwrap();
    let started = Instant::now();
    let closed = thread::spawn(|| drop(lines()));
    while started.elapsed() < Duration::from_millis(limit) {
        if closed.is_finished() {
            return;
        }
        if !pending(dir).is_empty() {
            println!("ready");
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    println!("timeout");
}

fn board(dir: &Path, options: &[String]) {
    let option = |name| {
        let at = options.iter().position(|o| o == name)?;
        options.get(at + 1)
    };
    if !options.is_empty() && dir.join("old-gaebu").exists() {
        process::exit(2);
    }
    if dir.join("stuck-gaebu").exists() {
        thread::sleep(Duration::from_secs(60));
    }
    let wait = option("--wait").map_or(0, |s| s.parse().unwrap());
    let end = Instant::now() + Duration::from_secs(wait);
    let Some(token) = option("--since") else {
        return println!("{}", load(dir, "board"));
    };
    let same = format!("\"token\":\"{token}\"");
    loop {
        let board = load(dir, "board");
        if !board.contains(&same) {
            return println!("{board}");
        }
        if Instant::now() >= end {
            append(dir, "quiet", "unchanged");
            return println!("{{\"rev\":1,{same},\"unchanged\":true}}");
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn main() {
    if env::args().nth(1).as_deref() == Some("board") {
        let path = env::current_exe().unwrap();
        let options: Vec<_> = env::args().skip(3).collect();
        board(path.parent().unwrap(), &options);
        return;
    }
    if env::args().skip(1).eq(["agents", "--json"]) {
        let path = env::current_exe().unwrap();
        let sessions = load(path.parent().unwrap(), "activity");
        println!("{}", if sessions.is_empty() { "[]" } else { &sessions });
        return;
    }
    let db = env::var_os("PAGER_DB").expect("test DB must be passed to the child");
    let dir = Path::new(&db).parent().unwrap();
    if let Ok(delay) = load(dir, "delay").trim().parse() {
        thread::sleep(Duration::from_millis(delay));
    }
    let args: Vec<_> = env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["who"] => who(dir, false),
        ["who", "--json"] if dir.join("table-only").exists() => process::exit(1),
        ["who", "--json"] => who(dir, true),
        ["relay", "id"] => println!("{PAGER}"),
        ["peer", "ls"] => match load(dir, "peer").as_str() {
            "" => println!("no peers — register one with: pager peer add <name> --store <id>"),
            store => {
                println!("NAME         STORE      PENDING  SEQ");
                println!("discord      {store}    0       0");
            }
        },
        ["peer", "add", "discord", "--store", store] => {
            fs::write(dir.join("peer"), store).unwrap();
        }
        ["relay", "out", "--peer", "discord", "--limit", limit] => {
            for line in pending(dir).iter().take(limit.parse().unwrap()) {
                println!("{line}");
            }
        }
        ["relay", "in", "--peer", "discord"] => import(dir),
        ["relay", "ack", "--peer", "discord"] => {
            for line in lines() {
                if matches!(field(&line, "status"), "imported" | "duplicate" | "rejected") {
                    append(dir, "acks", &line);
                }
            }
        }
        ["relay", "wait", "--peer", "discord", "--timeout", limit] => wait(dir, limit),
        _ => {
            eprintln!("unexpected pager command: {args:?}");
            process::exit(1);
        }
    }
}
