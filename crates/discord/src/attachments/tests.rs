use std::collections::BTreeMap;
use std::path::Path;

use meolli_discord_fake::world::{GUILD, HOME, PERSON, World};
use serde_json::{Value, json};

use super::{Attachments, Upload};
use crate::{DiscordClient, Error, Snowflake};

fn client(world: &World) -> DiscordClient {
    let target = json!({"guild":GUILD.to_string(),"channel":HOME.to_string(),
        "allowed_users":[PERSON.to_string()]});
    let target = serde_json::from_value(target).unwrap();
    DiscordClient::loopback(target, "token", &world.rest_url()).unwrap()
}

fn home() -> Snowflake {
    HOME.to_string().parse().unwrap()
}

fn upload(dir: &Path, name: &str, bytes: &[u8]) -> Upload {
    let path = dir.join(format!("copy of {name}"));
    std::fs::write(&path, bytes).unwrap();
    Upload {
        name: name.into(),
        title: None,
        path,
    }
}

fn body(files: &[&str]) -> Value {
    let files = files
        .iter()
        .map(|name| json!({"type":13,"file":{"url":format!("attachment://{name}")}}));
    let text = json!({"id":7,"type":10,"content":"Files"});
    let components: Vec<_> = [text].into_iter().chain(files).collect();
    json!({"flags":32768,"components":components})
}

#[test]
fn a_message_gains_keeps_and_loses_files() {
    let world = World::start().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let discord = client(&world);
    let voice = discord.voice(home(), "agent").unwrap();
    let first = Attachments {
        kept: BTreeMap::new(),
        added: vec![
            // Bytes that look like the end of a form's part.
            upload(dir.path(), "a.bin", b"\r\n--\r\n\0\xff"),
            Upload {
                title: Some("보고서.pdf".into()),
                ..upload(dir.path(), "b.pdf", b"b")
            },
        ],
    };
    for spoken in [false, true] {
        let shown = body(&["a.bin", "b.pdf"]);
        let sent = if spoken {
            discord.speak_in(home(), (&shown, &first), &voice)
        } else {
            discord.post_in(home(), (&shown, &first), "nonce")
        }
        .unwrap();
        let id: u64 = sent.id.to_string().parse().unwrap();
        let names: Vec<_> = sent.files.keys().map(String::as_str).collect();
        assert_eq!(names, ["a.bin", "b.pdf"]);
        assert_eq!(world.files(id)[0].1, b"\r\n--\r\n\0\xff");
        let posted = world.seen().pop().unwrap();
        assert_eq!(posted.files, ["a.bin", "b.pdf"]);
        assert_eq!(posted.body["attachments"][1]["title"], "보고서.pdf");
        let found = discord.history(home(), None).unwrap().pop().unwrap();
        assert_eq!(found.files(), sent.files, "a lost answer can be looked up");

        let edit = |shown: &Value, files: &Attachments| {
            if spoken {
                discord.edit_spoken(home(), sent.id, 7, (shown, files))
            } else {
                discord.edit_in(home(), sent.id, 7, (shown, files))
            }
            .unwrap()
            .files
        };
        // b.pdf stays in the message although no component shows it.
        let second = Attachments {
            kept: sent.files.clone(),
            added: vec![upload(dir.path(), "c.txt", b"c")],
        };
        let files = edit(&body(&["a.bin", "c.txt"]), &second);
        assert_eq!(files.len(), 2);
        assert_eq!(files["a.bin"], sent.files["a.bin"]);
        assert_eq!(world.files(id).len(), 3);
        assert_eq!(world.seen().pop().unwrap().files, ["c.txt"]);

        let third = Attachments {
            kept: BTreeMap::from([("b.pdf".into(), sent.files["b.pdf"])]),
            added: Vec::new(),
        };
        assert_eq!(edit(&body(&["b.pdf"]), &third).len(), 1);
        assert_eq!(world.files(id).len(), 1);
        assert_eq!(edit(&body(&[]), &Attachments::default()).len(), 0);
        assert_eq!(world.files(id).len(), 0);
    }
}

#[test]
fn a_file_that_is_gone_stops_the_message() {
    let world = World::start().unwrap();
    let discord = client(&world);
    let files = Attachments {
        kept: BTreeMap::new(),
        added: vec![Upload {
            name: "gone.png".into(),
            title: None,
            path: "/nowhere/gone.png".into(),
        }],
    };
    let error = discord
        .post_in(home(), (&body(&["gone.png"]), &files), "nonce")
        .unwrap_err();
    assert!(matches!(&error, Error::Unreadable(name) if name == "gone.png"));
    assert!(error.is_refusal());
    assert!(world.seen().iter().all(|seen| seen.method == "GET"));
}

#[test]
fn a_message_read_back_can_be_edited_with_its_files() {
    let world = World::start().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let discord = client(&world);
    let files = Attachments {
        kept: BTreeMap::new(),
        added: vec![upload(dir.path(), "a.txt", b"a")],
    };
    let sent = discord.post((&body(&["a.txt"]), &files)).unwrap();
    let existing = discord.editable(sent.id).unwrap();
    assert_eq!(
        existing.body()["components"][1]["file"]["url"],
        "attachment://a.txt"
    );
    let receipt = discord.edit(&existing, existing.body()).unwrap();
    assert_eq!(receipt.files, sent.files);
}
