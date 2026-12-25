use meolli_discord_fake::world::{ELSEWHERE, Fault, GUILD, HOME, PERSON, World};
use serde_json::json;

use super::*;

const CREATE: &str = "/guilds/10/channels";

struct Server {
    world: World,
    discord: DiscordClient,
    dir: tempfile::TempDir,
}

impl Server {
    fn new() -> Self {
        let world = World::start().unwrap();
        let target = json!({"guild":GUILD.to_string(),"channel":HOME.to_string(),
            "allowed_users":[PERSON.to_string()],"whole_server":true});
        let target = serde_json::from_value(target).unwrap();
        Self {
            discord: DiscordClient::loopback(target, "token", &world.rest_url()).unwrap(),
            world,
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn make(&self, name: &str, retry: bool) -> Result<(ServerChannel, bool)> {
        let wanted = Channel {
            name: name.into(),
            kind: Kind::Text,
            topic: Some("Plans".into()),
            everyone: false,
            retry,
        };
        settle(
            &self.discord,
            &wanted,
            &self.dir.path().join("state/channels.json"),
        )
    }

    /// How often Discord was asked to create a channel.
    fn creates(&self) -> usize {
        let seen = self.world.seen();
        seen.iter().filter(|seen| seen.method == "POST").count()
    }
}

#[test]
fn a_channel_is_created_once_for_the_readers_of_the_home_channel() {
    let server = Server::new();
    let (made, created) = server.make("Big Project", false).unwrap();
    assert!(created);
    let seen = server.world.seen();
    let request = seen.iter().find(|seen| seen.method == "POST").unwrap();
    assert_eq!(request.body["topic"], "Plans");
    assert_eq!(request.body["permission_overwrites"][0]["deny"], "1024");
    let (found, created) = server.make("big-project", false).unwrap();
    assert_eq!((found.id, created), (made.id, false));
    assert_eq!(server.creates(), 1);
}

#[test]
fn a_voice_channel_of_the_same_name_is_another_channel() {
    let server = Server::new();
    server.world.add_channel(40, 2, "plans");
    assert!(server.make("plans", false).unwrap().1);
}

#[test]
fn a_lost_answer_finds_the_created_channel() {
    let server = Server::new();
    server
        .world
        .fault(Fault::lose_reply("POST", CREATE).times(1));
    assert!(server.make("plans", false).unwrap().1);
    assert_eq!(server.creates(), 1);
    assert!(!server.make("plans", false).unwrap().1);
}

#[test]
fn an_attempt_without_an_outcome_is_not_repeated_unasked() {
    let server = Server::new();
    let lost = Fault::refuse("POST", CREATE, 502, 0).times(1);
    server.world.fault(lost);
    server.make("plans", false).unwrap_err();
    let error = server.make("Plans!", false).unwrap_err().to_string();
    assert!(error.contains("--retry"), "{error}");
    assert_eq!(server.creates(), 1);
    assert!(server.make("other", false).unwrap().1);
    assert!(server.make("plans", true).unwrap().1);
    assert!(!server.make("plans", false).unwrap().1);
}

#[test]
fn a_refusal_leaves_nothing_open_and_says_why() {
    let server = Server::new();
    let refusal = Fault::refuse("POST", CREATE, 400, 50_035).times(1);
    server.world.fault(refusal);
    let error = server.make("plans", false).unwrap_err().to_string();
    assert!(error.contains("refused by the fake"), "{error}");
    assert!(server.make("plans", false).unwrap().1);
}

#[test]
fn channels_with_one_name_are_listed_for_a_choice() {
    let server = Server::new();
    server.world.add_channel(41, 0, "elsewhere");
    let error = server.make("elsewhere", false).unwrap_err().to_string();
    assert!(error.contains(&format!("c{ELSEWHERE} text #elsewhere")));
    assert!(error.contains("c41 text #elsewhere"));
    assert_eq!(server.creates(), 0);
}
