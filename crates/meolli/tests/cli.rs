use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

const CLI: &str = env!("CARGO_BIN_EXE_meolli");
const CATALOG: &str = "urn:meolli:catalog:discord:v1";

fn run(home: &Path, args: &[&str], input: &str) -> Output {
    let mut command = Command::new(CLI);
    for key in ["HOME", "PATH"] {
        Command::env(&mut command, key, home);
    }
    for key in [
        "MEOLLI_CONFIG",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_STATE_HOME",
    ] {
        Command::env_remove(&mut command, key);
    }
    let mut process = command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    process
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    process.wait_with_output().unwrap()
}

#[cfg(windows)]
#[test]
fn the_service_retries_a_failed_launch_and_logs_it_in_the_state_directory() {
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("service.json"), "[]").unwrap();
    let launcher = dir.path().join("meolli-service.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_meolli-service"), &launcher).unwrap();
    // The sibling meolli.exe is missing, so no Discord connection is possible.
    let mut child = Command::new(launcher)
        .current_dir(dir.path())
        .spawn()
        .unwrap();
    let started = Instant::now();
    let log = dir.path().join("service.log");
    let retried = loop {
        if std::fs::read_to_string(&log)
            .is_ok_and(|text| text.matches("could not launch").count() >= 2)
        {
            break true;
        }
        if started.elapsed() > Duration::from_secs(12) || child.try_wait().unwrap().is_some() {
            break false;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(retried);
    assert!(started.elapsed() >= Duration::from_secs(5));
}

fn tagged(value: &Value) -> String {
    format!("<a2ui-json>{value}</a2ui-json>")
}

fn diagnostic(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

#[test]
fn local_check_handles_text_and_fails_with_a_part_number() {
    let home = tempfile::tempdir().unwrap();
    assert!(run(home.path(), &["check"], "Hello").status.success());
    let bad = run(home.path(), &["check"], "One\n<a2ui-json>[");
    assert!(!bad.status.success());
    assert!(diagnostic(&bad).starts_with("meolli error in part 2"));
    let huge = run(home.path(), &["check"], &"x".repeat(20_001));
    assert!(!huge.status.success());
    assert!(diagnostic(&huge).contains("five Discord messages"));
    assert!(
        !run(home.path(), &["check"], "[bad](http://example.org)")
            .status
            .success()
    );
    let file = home.path().join("body.txt");
    std::fs::write(&file, "Meolli renders prose too").unwrap();
    assert!(
        run(home.path(), &["check", file.to_str().unwrap()], "")
            .status
            .success()
    );
}

#[test]
fn discord_applies_known_surfaces_per_message() {
    let home = tempfile::tempdir().unwrap();
    let create = tagged(&json!({"version":"1.0","createSurface":{
        "surfaceId":"surface","catalogId": CATALOG,"components":[
            {"id":"root","component":"Message","children":["caption"]}
        ]
    }}));
    let update = tagged(&json!({"version":"1.0","updateComponents":{
        "surfaceId":"surface","components":[
            {"id":"caption","component":"TextDisplay","content":"Hello"}
        ]
    }}));
    let output = run(home.path(), &["check"], &format!("{create}\n{update}"));
    assert!(!output.status.success());
    assert!(diagnostic(&output).contains("Dangling reference"));
}

#[test]
fn prior_surface_updates_check_only_available_facts() {
    let home = tempfile::tempdir().unwrap();
    let text = |content: &str| {
        tagged(&json!({"version":"1.0","updateComponents":{
            "surfaceId":"prior","components":[{"id":"caption","component":"TextDisplay","content":content}]
        }}))
    };
    assert!(
        run(home.path(), &["check"], &text("Hello"))
            .status
            .success()
    );
    let long = run(home.path(), &["check"], &text(&"x".repeat(4001)));
    assert!(!long.status.success());
    assert!(diagnostic(&long).contains("4000 characters"));
    let writes = tagged(&json!([
        {"version":"1.0","updateDataModel":{"surfaceId":"prior","path":"/items/0","value":1}},
        {"version":"1.0","updateDataModel":{"surfaceId":"prior","path":"/items/meta","value":2}}
    ]));
    assert!(run(home.path(), &["check"], &writes).status.success());
    let invalid_path = tagged(&json!({"version":"1.0","updateDataModel":{
        "surfaceId":"prior","path":"relative","value":1
    }}));
    let invalid = run(home.path(), &["check"], &invalid_path);
    assert!(!invalid.status.success());
    assert!(diagnostic(&invalid).contains("Invalid path syntax"));

    let trigger = tagged(&json!({"version":"1.0","updateComponents":{
        "surfaceId":"prior","components":[{"id":"trigger","component":"Button","label":"Open"}]
    }}));
    assert!(run(home.path(), &["check"], &trigger).status.success());
}

#[test]
fn a_renderer_call_is_refused_for_the_discord_catalog() {
    let home = tempfile::tempdir().unwrap();
    let call = tagged(&json!({"version":"1.0","callRendererFunction":{
        "functionCallId":"call", "callFunction":{"@call":"format","catalogId":CATALOG}
    }}));
    let output = run(home.path(), &["check"], &call);
    assert!(!output.status.success());
    let error = diagnostic(&output);
    assert!(error.contains("INVALID_FUNCTION_CALL"));
    assert!(error.contains("\"functionCallId\":\"call\""));
}

#[cfg(unix)]
#[test]
fn send_keeps_the_body_positional_and_validates_before_running_pager() {
    use std::os::unix::fs::PermissionsExt as _;
    let home = tempfile::tempdir().unwrap();
    let pager = home.path().join("pager");
    std::fs::write(
        &pager,
        "#!/bin/sh\nprintf '%s\\n' \"$@\"\nif [ \"$3\" = refused ]; then exit 7; fi\n",
    )
    .unwrap();
    std::fs::set_permissions(&pager, std::fs::Permissions::from_mode(0o700)).unwrap();
    let valid = run(home.path(), &["send", "home@discord", "hello world"], "");
    assert!(valid.status.success(), "{}", diagnostic(&valid));
    assert_eq!(valid.stdout, b"send\n--\nhome@discord\nhello world\n");
    let flag = run(home.path(), &["send", "home@discord"], "--human");
    assert!(flag.status.success(), "{}", diagnostic(&flag));
    assert_eq!(flag.stdout, b"send\n--\nhome@discord\n--human\n");
    let bad = run(home.path(), &["send", "home@discord"], "<a2ui-json>bad");
    assert!(!bad.status.success());
    assert_eq!(bad.stdout, b"");
    let refused = run(home.path(), &["send", "refused", "Hello"], "");
    assert!(!refused.status.success());
    assert!(diagnostic(&refused).contains("pager send failed"));
}

/// A home whose `pager` prints what it was given.
#[cfg(unix)]
fn with_pager() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt as _;
    let home = tempfile::tempdir().unwrap();
    let pager = home.path().join("pager");
    std::fs::write(&pager, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n").unwrap();
    std::fs::set_permissions(&pager, std::fs::Permissions::from_mode(0o700)).unwrap();
    home
}

#[cfg(unix)]
fn approve(home: &Path, command: &str, target: &str, folder: &str, note: &str) -> Output {
    let args = [
        "approve",
        "home@discord",
        "--target",
        target,
        "--folder",
        folder,
        "--note",
        note,
    ];
    run(home, &args, command)
}

#[cfg(unix)]
#[test]
fn an_approval_card_shows_the_command_and_gives_the_same_letters_back() {
    let home = with_pager();
    let folder = home.path().to_str().unwrap();
    let command = "git push --force ssh://git@example.com/me/site.git 'main:main' \\\n  --tags";
    let context = json!({"command": command, "target": "me/site", "folder": folder});
    let mut ids = Vec::new();
    for (note, label, result) in [
        ("- Three commits are lost.", "Run", "**Run was chosen.**"),
        (
            "커밋 세 개가 사라집니다.",
            "실행",
            "**실행을 고르셨습니다.**",
        ),
    ] {
        let sent = approve(
            home.path(),
            &format!("{command}\n"),
            "me/site",
            folder,
            note,
        );
        assert!(sent.status.success(), "{}", diagnostic(&sent));
        let sent = String::from_utf8(sent.stdout).unwrap();
        let body = sent
            .strip_prefix("send\n--\nhome@discord\n<a2ui-json>\n")
            .unwrap();
        let messages: Value = serde_json::from_str(body.lines().next().unwrap()).unwrap();
        let surface = &messages[0]["createSurface"];
        let id = surface["surfaceId"].as_str().unwrap();
        assert!(body.contains(&format!(
            r#"{{"surfaceId":"{id}","path":"/answer","value":"done"}}"#
        )));
        ids.push(surface["surfaceId"].clone());
        let component = |id: &str| {
            let all = surface["components"].as_array().unwrap();
            all.iter().find(|c| c["id"] == id).unwrap().clone()
        };
        assert_eq!(
            component("command")["content"],
            format!("```sh\n{command}\n```")
        );
        assert_eq!(component("note")["content"], note);
        assert!(
            component("allowed")["content"]
                .as_str()
                .unwrap()
                .starts_with(result)
        );
        assert!(
            component("place")["content"]
                .as_str()
                .unwrap()
                .contains("`me/site`")
        );
        assert_eq!(component("approve")["label"], label);
        for name in ["approve", "decline"] {
            assert_eq!(
                component(name)["action"]["event"],
                json!({"name": name, "context": context})
            );
        }
    }
    assert_ne!(ids[0], ids[1]);

    let here = [
        "approve",
        "home@discord",
        "--target",
        "me/site",
        "--note",
        "Gone.",
    ];
    let sent = run(home.path(), &here, "true");
    let folder = std::env::current_dir().unwrap();
    let shown = format!("\"folder\":\"{}\"", folder.display());
    assert!(String::from_utf8(sent.stdout).unwrap().contains(&shown));
}

#[cfg(unix)]
#[test]
fn an_approval_that_would_mislead_or_reach_nobody_is_refused() {
    let home = with_pager();
    let folder = home.path().to_str().unwrap();
    let long = "a".repeat(4_000);
    let aside = format!("git status{}; rm -rf .", " ".repeat(41));
    for command in [
        "",
        "rm a\u{202e}b",
        "rm -rf ./build\u{a0}# /srv",
        "rm -rf ./build\u{2003}# /srv",
        "rm a\u{2800}b",
        "git push --force origin main\u{200d}",
        "git status\n\n\n\nrm -rf .",
        &aside,
        "echo '```'",
        &long,
    ] {
        let refused = approve(home.path(), command, "me/site", folder, "Gone.");
        assert!(!refused.status.success(), "{command:?}");
        assert_eq!(refused.stdout, b"", "{command:?}");
    }
    let wide = format!("me/site{}other/site", " ".repeat(41));
    for (target, folder, note, problem) in [
        ("me/`site", folder, "Gone.", "the target holds a backtick"),
        (&wide, folder, "Gone.", "the target is empty or holds"),
        ("me/site", folder, " ", "the note is empty"),
        (
            "me/site",
            folder,
            "Gone.\n```sh\ntrue\n```",
            "the note holds ```",
        ),
        ("me/site", ".", "Gone.", "the whole path of a folder"),
        (
            "me/site",
            "/no/such/folder",
            "Gone.",
            "the whole path of a folder",
        ),
    ] {
        let refused = approve(home.path(), "true", target, folder, note);
        assert!(!refused.status.success(), "{problem}");
        assert!(
            diagnostic(&refused).contains(problem),
            "{}",
            diagnostic(&refused)
        );
    }
    let peer = [
        "approve", "helper", "--target", "me/site", "--note", "Gone.",
    ];
    let refused = run(home.path(), &peer, "true");
    assert!(diagnostic(&refused).contains("needs a Discord address"));
}

#[test]
fn schema_prints_what_was_named_and_refuses_an_unknown_name() {
    let home = tempfile::tempdir().unwrap();
    let out = run(home.path(), &["schema", "Container", "Label"], "");
    assert!(out.status.success(), "{}", diagnostic(&out));
    let printed = String::from_utf8(out.stdout).unwrap();
    let schemas: Vec<Value> = printed
        .lines()
        .filter(|line| !line.starts_with("### "))
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(schemas.len(), 2);
    assert!(schemas[0]["properties"]["accentColor"].is_object());
    assert_eq!(schemas[1]["allowedParents"], json!(["Modal"]));

    let unknown = run(home.path(), &["schema", "Container", "Box"], "");
    assert!(!unknown.status.success());
    assert_eq!(unknown.stdout, b"");
    assert!(diagnostic(&unknown).starts_with("meolli error"));
    assert!(diagnostic(&unknown).contains("'Box'"));
}

#[test]
fn skill_installs_and_reinstalls_without_discord_configuration() {
    let home = tempfile::tempdir().unwrap();
    let canonical = home.path().join(".local/share/meolli/skills/meolli");
    for _ in 0..2 {
        let out = run(home.path(), &["skill", "install"], "");
        assert!(out.status.success(), "{}", diagnostic(&out));
    }
    let skill = std::fs::read_to_string(canonical.join("SKILL.md")).unwrap();
    assert!(skill.contains("### Examples:"));
    assert!(skill.contains("The report is ready for review."));
    assert!(skill.contains("meolli send <address>"));
    assert!(skill.contains("digits and underscores"));
    assert!(skill.contains("- File: "));
    for relative in [".claude/skills/meolli", ".agents/skills/meolli"] {
        #[cfg(windows)]
        assert!(junction::exists(home.path().join(relative)).unwrap());
        assert_eq!(
            std::fs::read_link(home.path().join(relative)).unwrap(),
            canonical
        );
    }
}

#[cfg(windows)]
#[test]
fn skill_install_refuses_a_junction_to_someone_elses_skill() {
    let home = tempfile::tempdir().unwrap();
    let skills = home.path().join(".agents/skills");
    std::fs::create_dir_all(&skills).unwrap();
    let other = home.path().join("another skill");
    std::fs::create_dir(&other).unwrap();
    std::fs::write(other.join("SKILL.md"), "private").unwrap();
    junction::create(&other, skills.join("meolli")).unwrap();
    let out = run(home.path(), &["skill", "install"], "");
    assert!(!out.status.success());
    assert!(diagnostic(&out).contains("unmanaged skill path"));
    assert_eq!(
        std::fs::read_to_string(other.join("SKILL.md")).unwrap(),
        "private"
    );
}

#[test]
fn a_stream_is_kept_with_times_and_repeated() {
    let home = tempfile::tempdir().unwrap();
    let out = run(home.path(), &["stream", "tests"], "one\ntwo\n");
    assert!(out.status.success(), "{}", diagnostic(&out));
    assert_eq!(out.stdout, b"one\ntwo\n");
    let kept =
        std::fs::read_to_string(home.path().join(".local/state/meolli/streams/tests")).unwrap();
    let lines: Vec<Value> = kept
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(lines[0]["id"].is_string());
    let texts: Vec<_> = lines[1..].iter().map(|line| line[1].clone()).collect();
    assert_eq!(texts, [json!("one"), json!("two"), Value::Null]);

    let refused = run(home.path(), &["stream", "../tests"], "");
    assert!(!refused.status.success());
    assert!(diagnostic(&refused).contains("a stream name has at most"));
}

#[test]
fn the_web_view_is_set_up_once_and_keeps_its_identity() {
    let home = tempfile::tempdir().unwrap();
    let first = run(home.path(), &["discord", "web", "a.example.dev"], "");
    assert!(first.status.success(), "{}", diagnostic(&first));
    let public = String::from_utf8(first.stdout).unwrap();
    assert_eq!(public.trim().len(), 43);
    let file = home.path().join(".config/meolli/web.json");
    #[cfg(unix)]
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&file.metadata().unwrap().permissions()) & 0o777,
        0o600
    );
    assert!(
        !std::fs::read_to_string(&file)
            .unwrap()
            .contains(public.trim())
    );
    let second = run(home.path(), &["discord", "web", "b.example.dev"], "");
    assert_eq!(String::from_utf8(second.stdout).unwrap(), public);
    let bad = run(
        home.path(),
        &["discord", "web", "https://b.example.dev/x"],
        "",
    );
    assert!(!bad.status.success());
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("b.example.dev")
    );
}

#[test]
fn skill_install_refuses_an_unmanaged_skill_in_place() {
    let home = tempfile::tempdir().unwrap();
    let canonical = home.path().join(".local/share/meolli/skills/meolli");
    std::fs::create_dir_all(&canonical).unwrap();
    std::fs::write(canonical.join("SKILL.md"), "custom skill").unwrap();
    let out = run(home.path(), &["skill", "install"], "");
    assert!(!out.status.success());
    assert_eq!(
        std::fs::read_to_string(canonical.join("SKILL.md")).unwrap(),
        "custom skill"
    );
    assert!(!home.path().join(".claude/skills/meolli").exists());
}

fn with_file(address: &str) -> String {
    tagged(&json!({"version":"1.0","createSurface":{
        "surfaceId":"files","catalogId": CATALOG,"components":[
            {"id":"root","component":"Message","children":["report"]},
            {"id":"report","component":"File","url":address}
        ]
    }}))
}

#[test]
fn an_attached_file_can_be_shown() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("분기 보고서.pdf");
    std::fs::write(&file, "report").unwrap();
    let chart = home.path().join("chart.png");
    std::fs::write(&chart, "chart").unwrap();
    let attached = run(
        home.path(),
        &["attach", file.to_str().unwrap(), chart.to_str().unwrap()],
        "",
    );
    assert!(attached.status.success(), "{}", diagnostic(&attached));
    // Later changes to the original do not reach the message.
    std::fs::remove_file(&file).unwrap();
    let printed = String::from_utf8(attached.stdout).unwrap();
    let addresses: Vec<_> = printed.lines().collect();
    assert_eq!(addresses.len(), 2);
    assert!(addresses[0].starts_with("meolli-file:") && addresses[0].ends_with("/file.pdf"));
    assert!(addresses[1].ends_with("/chart.png"));
    for address in addresses {
        let checked = run(home.path(), &["check"], &with_file(address));
        assert!(checked.status.success(), "{}", diagnostic(&checked));
    }
}

#[test]
fn only_attached_files_are_accepted() {
    let home = tempfile::tempdir().unwrap();
    let empty = home.path().join("empty.txt");
    std::fs::write(&empty, "").unwrap();
    let big = home.path().join("big.bin");
    let size = 20 * 1024 * 1024 + 1;
    std::fs::File::create(&big).unwrap().set_len(size).unwrap();
    for (path, why) in [
        (empty, "is empty"),
        (big, "20 MiB"),
        (home.path().to_owned(), "is not a file"),
        (home.path().join("gone"), "gone"),
    ] {
        let refused = run(home.path(), &["attach", path.to_str().unwrap()], "");
        assert!(!refused.status.success());
        assert_eq!(refused.stdout.len(), 0);
        assert!(
            diagnostic(&refused).contains(why),
            "{}",
            diagnostic(&refused)
        );
    }
    let unknown = "meolli-file:0123456789abcdef01234567/report.pdf";
    let checked = run(home.path(), &["check"], &with_file(unknown));
    assert!(!checked.status.success());
    let problem = diagnostic(&checked);
    assert!(
        problem.contains("VALIDATION_FAILED")
            && problem.contains("/components/1/url")
            && problem.contains("meolli attach"),
        "{problem}"
    );
    // A part of a surface is checked the same.
    let part = tagged(&json!({"version":"1.0","updateDataModel":{
        "surfaceId":"files","path":"/shots","value":[{"url":unknown}]
    }}));
    let checked = run(home.path(), &["check"], &part);
    assert!(
        diagnostic(&checked).contains("/value/0/url"),
        "{}",
        diagnostic(&checked)
    );
}
