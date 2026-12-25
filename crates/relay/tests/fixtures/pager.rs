//! Stand-in for pager that scripts process and pipe behavior.

use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process;
use std::thread;
use std::time::Duration;

const PAGER: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const MEOLLI: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const OTHER: &str = "cccccccccccccccccccccccccccccccc";

fn message(seq: u32, version: u32, store: &str) -> String {
    format!(
        r#"{{"v":{version},"kind":"msg","link":{{"store":"{PAGER}","id":"link","seq":{seq}}},"origin":{{"store":"{PAGER}","id":{seq}}},"dst_store":"{store}","to":"home","from":"test-agent","label":"sample","hop":0,"body":"\ube44\uacf5\uac1c","event_id":"demo"}}"#,
    )
}

fn result(seq: u32, origin: u32, status: &str, reason: &str) -> String {
    format!(
        r#"{{"v":1,"kind":"result","store":"{PAGER}","max_v":2,"link":{{"store":"{MEOLLI}","id":"outgoing","seq":{seq}}},"origin_id":{origin},"status":"{status}","reason":"{reason}"}}"#,
    )
}

fn read_all() -> String {
    let mut bytes = String::new();
    io::stdin().read_to_string(&mut bytes).unwrap();
    bytes
}

fn peer(args: &[&str], db: &Path) {
    let state = db.with_extension("paired");
    match args {
        ["peer", "ls"] => match fs::read_to_string(state) {
            Ok(history) => {
                let store = history
                    .lines()
                    .last()
                    .unwrap()
                    .split_ascii_whitespace()
                    .last()
                    .unwrap();
                println!("NAME         STORE      PENDING  SEQ");
                println!("other        {OTHER}    0       17");
                println!("discord      {store}    1       23");
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                println!("no peers — register one with: pager peer add <name> --store <id>");
            }
            Err(error) => panic!("load fixture pairing: {error}"),
        },
        [
            "peer",
            operation @ ("add" | "rebind"),
            "discord",
            "--store",
            store,
        ] => {
            let mut history = fs::read_to_string(&state).unwrap_or_default();
            if *operation == "add" && !history.is_empty() {
                process::exit(1);
            }
            history.push_str(&format!("{operation} {store}\n"));
            fs::write(state, history).unwrap();
            if *operation == "add" && db.file_stem().unwrap() == "pair-race" {
                process::exit(1);
            }
            println!("paired successfully");
        }
        _ => panic!("unexpected peer command: {args:?}"),
    }
}

fn print_out(mode: &str, limit: &str) {
    assert_eq!(limit, "4");
    let first = message(17, 2, MEOLLI);
    println!("{first}");
    match mode {
        "out-good" => println!("{}", message(18, 2, MEOLLI)),
        "out-cut" => print!("{}", message(18, 2, MEOLLI)),
        "out-wrong-store" => println!("{}", message(18, 2, OTHER)),
        "out-gap" => println!("{}", message(19, 2, MEOLLI)),
        "out-unknown" => {
            println!("{}", message(18, 19, MEOLLI));
            println!("{}", message(19, 2, MEOLLI));
        }
        "out-too-long" => println!("{}", "a".repeat(1024 * 1024 + 5)),
        _ => panic!("unexpected out mode: {mode}"),
    }
}

fn import(mode: &str) {
    if mode == "in-pipes" {
        println!("{}", result(1, 101, "rejected", &"w".repeat(128 * 1024)));
        eprintln!("{}", "d".repeat(128 * 1024));
    }
    let input = read_all();
    assert!(input.ends_with('\n'));
    assert_eq!(input.lines().count(), 2);
    assert!(
        input.contains("\"kind\":\"msg\"")
            && input.contains("\"dst_store\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"")
    );
    if mode == "in-after-deferred" {
        println!("{}", result(1, 101, "deferred", "fixture gap"));
    } else if mode != "in-pipes" {
        println!("{}", result(1, 101, "imported", ""));
    }
    match mode {
        "in-good" | "in-pipes" | "in-after-deferred" => {
            println!("{}", result(2, 102, "duplicate", ""));
        }
        "in-cut" => {
            print!("{}", result(2, 102, "imported", ""));
            process::exit(3);
        }
        "in-io" => process::exit(1),
        "in-refused" => {
            println!("{}", result(2, 102, "refused", "fixture refusal"));
            process::exit(2);
        }
        "in-deferred" => println!("{}", result(2, 102, "deferred", "fixture gap")),
        "in-divergent" => println!("{}", result(2, 999, "imported", "")),
        "in-timeout" => {
            io::stdout().flush().unwrap();
            thread::sleep(Duration::from_secs(15));
        }
        _ => panic!("unexpected import mode: {mode}"),
    }
}

fn wait(mode: &str, db: &Path) {
    match mode {
        "wait-ready" | "wait-elapsed" => {
            let (done, stdin) = std::sync::mpsc::channel();
            thread::spawn(move || drop(done.send(read_all())));
            assert!(matches!(
                stdin.recv_timeout(Duration::from_millis(50)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ));
            println!(
                "{}",
                if mode == "wait-ready" {
                    "ready"
                } else {
                    "timeout"
                }
            );
        }
        "wait-fallback" => process::exit(2),
        "wait-malformed" => println!("unexpected wait reply"),
        "wait-empty" => {}
        "wait-cancel" => {
            fs::write(db.with_extension("started"), []).unwrap();
            assert!(read_all().is_empty());
            fs::write(db.with_extension("closed"), []).unwrap();
        }
        _ => panic!("unexpected wait mode: {mode}"),
    }
}

fn main() {
    let db = PathBuf::from(env::var_os("PAGER_DB").expect("test DB must be passed to the child"));
    let mode = db.file_stem().unwrap().to_str().unwrap();
    let argv: Vec<_> = env::args().skip(1).collect();
    let argv: Vec<_> = argv.iter().map(String::as_str).collect();
    match argv.as_slice() {
        #[cfg(windows)]
        ["relay", "id"] if mode == "own-console" => {
            let changed = process::Command::new("chcp.com").arg("855").output();
            assert!(changed.unwrap().status.success());
            println!("{PAGER}");
        }
        ["relay", "id"] => println!("{PAGER}"),
        ["peer", ..] => peer(&argv, &db),
        ["relay", "out", "--peer", "discord", "--limit", limit] => print_out(mode, limit),
        ["relay", "in", "--peer", "discord"] => import(mode),
        ["relay", "ack", "--peer", "discord"] => {
            let input = read_all();
            let lines: Vec<_> = input.lines().collect();
            assert!(input.ends_with('\n'));
            assert_eq!(lines.len(), 1);
            assert!(lines[0].contains("\"origin_id\":17"));
            assert!(lines[0].contains("\"status\":\"imported\""));
            if mode == "ack-cut" {
                process::exit(3);
            }
            eprintln!("acked 1, bounced 0, ignored 0");
        }
        ["relay", "wait", "--peer", "discord", "--timeout", "1000ms"] => wait(mode, &db),
        _ => panic!("unexpected pager command: {argv:?}"),
    }
}
