use meolli_discord_fake::world::{ELSEWHERE, Fault, GUILD, HOME, PERSON, World, direct};
use serde_json::{Value, json};

use super::segments;
use crate::{DiscordClient, Error};

/// A channel of another server the bot could reach.
const FOREIGN: u64 = 90;

fn client(world: &World, whole_server: bool) -> DiscordClient {
    let target = json!({"guild":GUILD.to_string(),"channel":HOME.to_string(),
        "allowed_users":[PERSON.to_string()],"whole_server":whole_server});
    let target = serde_json::from_value(target).unwrap();
    DiscordClient::loopback(target, "token", &world.rest_url()).unwrap()
}

/// The changes a call made, which are none when it was refused in time.
fn changes(world: &World) -> usize {
    world
        .seen()
        .iter()
        .filter(|seen| seen.method != "GET")
        .count()
}

#[test]
fn requests_inside_the_server_go_through() {
    let world = World::start().unwrap();
    let discord = client(&world, true);
    let guild = format!("/guilds/{GUILD}");
    assert_eq!(discord.call("get", &guild, None).unwrap()["id"], "10");
    let body = json!({"name":"plans","type":0,"parent_id":ELSEWHERE.to_string()});
    let made = discord
        .call("POST", &format!("{guild}/channels"), Some(&body))
        .unwrap();
    assert_eq!(made["name"], "plans");
    let path = format!("/channels/{ELSEWHERE}/messages?after=5&limit=2");
    discord.call("GET", &path, None).unwrap();
    let seen = world.seen();
    assert_eq!(seen.last().unwrap().target, path);
}

#[test]
fn nothing_reaches_another_server() {
    let world = World::start().unwrap();
    world.add_foreign_channel(FOREIGN);
    let discord = client(&world, true);
    let paths = [
        "/guilds/99".to_owned(),
        "/guilds/99/channels".into(),
        "/guilds/010".into(),
        format!("/channels/{FOREIGN}"),
        format!("/channels/{FOREIGN}/messages"),
        format!("/channels/{}/messages", direct(PERSON)),
        format!("/channels/{ELSEWHERE}/followers"),
        format!("/channels/{ELSEWHERE}/messages/5/crosspost"),
        format!("/channels/{HOME}"),
        "/users/@me".into(),
        "/users/@me/guilds/10".into(),
        "/applications/@me".into(),
        "/webhooks/15/hook-token".into(),
        format!("/stage-instances/{FOREIGN}"),
        format!("/guilds/{GUILD}/../../users/@me"),
        format!("/guilds/{GUILD}/%2e%2e/99"),
        format!("/guilds/{GUILD}/x%2F..%2F..%2F99"),
        format!("/guilds/{GUILD}\\..\\99"),
        format!("/guilds/{GUILD}//channels"),
        "guilds/99".into(),
        format!("/channels/{ELSEWHERE}/%66ollowers"),
        format!("/channels/{ELSEWHERE}/messages/5/cros%73post"),
        "https://example.com/guilds/10".into(),
        String::new(),
    ];
    for path in paths {
        assert!(discord.call("DELETE", &path, None).is_err(), "{path}");
    }
    let other = FOREIGN.to_string();
    let bodies = [
        json!({"guild_id":"99"}),
        json!({"parent_id":other}),
        json!({"webhook_channel_id":other}),
        json!([{"id":"14","parent_id":other}]),
        json!({"message_reference":{"type":1,"channel_id":other,"message_id":"5"}}),
        json!({"exempt_channel_ids":[ELSEWHERE.to_string(), other]}),
        json!({"channel_id":FOREIGN}),
        json!({"channel_id":{"id":other}}),
    ];
    for body in bodies {
        let path = format!("/channels/{ELSEWHERE}/messages");
        assert!(discord.call("POST", &path, Some(&body)).is_err(), "{body}");
    }
    assert_eq!(changes(&world), 0);
}

#[test]
fn a_home_channel_alone_gives_no_access_to_the_server() {
    let world = World::start().unwrap();
    let discord = client(&world, false);
    let path = format!("/channels/{HOME}");
    discord.call("GET", &path, None).unwrap_err();
    assert!(world.seen().is_empty());
}

#[test]
fn a_webhook_shows_neither_its_token_nor_its_address() {
    let world = World::start().unwrap();
    let discord = client(&world, true);
    let path = format!("/channels/{ELSEWHERE}/webhooks");
    let made = discord.call("POST", &path, Some(&json!({"name":"news"})));
    let listed = discord.call("GET", &path, None).unwrap();
    for answer in [made.unwrap(), listed] {
        let text = answer.to_string();
        assert!(text.contains("\"id\""));
        assert!(!text.contains("token") && !text.contains("url"), "{text}");
    }
}

#[test]
fn a_webhook_is_reached_by_its_id_with_the_bots_rights() {
    let world = World::start().unwrap();
    let discord = client(&world, true);
    let hooks = format!("/channels/{ELSEWHERE}/webhooks");
    let made = discord.call("POST", &hooks, Some(&json!({"name":"news"})));
    let path = format!("/webhooks/{}", made.unwrap()["id"].as_str().unwrap());
    let found = discord.call("GET", &path, None).unwrap();
    assert_eq!(found["channel_id"], ELSEWHERE.to_string());
    discord.call("DELETE", &path, None).unwrap();
    discord.call("GET", &path, None).unwrap_err();
}

#[test]
fn a_lost_answer_to_a_change_is_reported_as_uncertain() {
    let world = World::start().unwrap();
    let discord = client(&world, true);
    let path = format!("/guilds/{GUILD}/channels");
    world.fault(Fault::lose_reply("POST", &path).times(1));
    let made = discord.call("POST", &path, Some(&json!({"name":"plans"})));
    assert!(matches!(made, Err(Error::Uncertain)));
    world.fault(Fault::refuse("POST", &path, 400, 50_035).times(1));
    let refused = discord.call("POST", &path, Some(&Value::Null)).unwrap_err();
    assert!(refused.detail().unwrap().contains("refused by the fake"));
}

#[test]
fn a_path_means_what_it_says() {
    let reaction = "/channels/14/messages/5/reactions/%F0%9F%91%80/@me";
    assert_eq!(segments(reaction).unwrap().len(), 7);
    assert!(segments("/guilds/10/emojis/name:5").is_some());
    assert_eq!(segments("guilds/10"), segments("/guilds/10"));
    for path in [
        "/guilds/.",
        "/guilds/%2E%2e",
        "/guilds/10/",
        "/guilds/10#x",
        "/guilds/10/%",
        "/guilds/10/%zz",
        "/guilds/1 0",
    ] {
        assert!(segments(path).is_none(), "{path}");
    }
}
