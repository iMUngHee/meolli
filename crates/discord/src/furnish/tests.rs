use meolli_discord_fake::world::{Fault, GUILD, HOME, PERSON, World};
use serde_json::{Value, json};

use super::{GUIDE, words};
use crate::DiscordClient;

fn client(world: &World) -> DiscordClient {
    let target = json!({"guild":GUILD.to_string(),"channel":HOME.to_string(),
        "allowed_users":[PERSON.to_string()]});
    let target = serde_json::from_value(target).unwrap();
    DiscordClient::loopback(target, "token", &world.rest_url()).unwrap()
}

/// Furnishes everything and returns what changed.
fn furnish(world: &World, own_server: bool) -> Vec<&'static str> {
    client(world)
        .furnish(own_server)
        .into_iter()
        .filter(|step| *step.result.as_ref().unwrap())
        .map(|step| step.what)
        .collect()
}

fn is_image(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|data| data.starts_with("data:image/png;base64,iVBOR"))
}

#[test]
fn a_second_run_changes_nothing() {
    let world = World::start().unwrap();
    assert_eq!(furnish(&world, true).len(), 7);
    assert_eq!(world.look("server")["name"], "meolli");
    assert!(is_image(&world.look("server")["icon"]));
    assert!(is_image(&world.look("bot")["avatar"]) && is_image(&world.look("bot")["banner"]));
    assert!(is_image(&world.look("webhook")["avatar"]));
    let channel = json!({"name":"talk","topic":"Talking with agents from afar."});
    assert_eq!(world.look("channel"), channel);
    assert_eq!(world.look("application")["description"], channel["topic"]);
    assert_eq!(world.emojis().len(), 8);
    let [(_, guide)] = world.posts(HOME).try_into().unwrap();
    assert_eq!(guide[0]["id"], GUIDE);
    assert!(
        words(&guide)
            .iter()
            .any(|text| text.contains("The thread stays open"))
    );

    world.clear_seen();
    assert_eq!(furnish(&world, true), [""; 0]);
    assert!(world.seen().iter().all(|seen| seen.method == "GET"));
}

#[test]
fn a_shared_server_keeps_its_name() {
    let world = World::start().unwrap();
    furnish(&world, false);
    assert_eq!(world.look("server"), Value::Null);
}

#[test]
fn an_outdated_guide_is_edited_in_place() {
    let world = World::start().unwrap();
    furnish(&world, false);
    let (id, current) = world.posts(HOME).remove(0);
    let old = json!({"flags":32768,"components":[
        {"type":17,"id":GUIDE,"components":[{"type":10,"content":"Old words"}]}]});
    client(&world)
        .edit_in(
            HOME.to_string().parse().unwrap(),
            id.to_string().parse().unwrap(),
            GUIDE,
            &old,
        )
        .unwrap();
    assert_eq!(furnish(&world, false), ["the pinned guide"]);
    let [(same, body)] = world.posts(HOME).try_into().unwrap();
    assert_eq!((same, words(&body)), (id, words(&current)));
}

#[test]
fn one_refusal_does_not_stop_the_other_steps() {
    let world = World::start().unwrap();
    world.fault(Fault::refuse("PATCH", "/users/@me", 403, 50_013));
    let steps = client(&world).furnish(true);
    let failed: Vec<_> = steps
        .iter()
        .filter(|step| step.result.is_err())
        .map(|step| step.what)
        .collect();
    assert_eq!(failed, ["the bot's profile"]);
    assert_eq!(world.emojis().len(), 8);
}

#[test]
fn a_guide_behind_many_newer_pins_is_not_posted_again() {
    let world = World::start().unwrap();
    furnish(&world, false);
    for _ in 0..60 {
        world.pin(world.say(HOME, "worth keeping"));
    }
    assert_eq!(furnish(&world, false), [""; 0]);
}

#[test]
fn an_interrupted_guide_is_completed() {
    let messages = format!("/channels/{HOME}/messages");
    for lost in [
        Fault::lose_reply("POST", &messages),
        Fault::refuse("PUT", format!("{messages}/pins/"), 403, 50_013),
    ] {
        let world = World::start().unwrap();
        world.fault(lost);
        let steps = client(&world).furnish(false);
        let failed = steps.iter().find(|step| step.result.is_err()).unwrap();
        assert_eq!(failed.what, "the pinned guide");
        world.heal();
        assert_eq!(furnish(&world, false), ["the pinned guide"]);
        assert_eq!(furnish(&world, false), [""; 0]);
        assert_eq!(world.posts(HOME).len(), 1);
    }
}

#[test]
fn a_topic_that_a_person_wrote_stays() {
    let world = World::start().unwrap();
    let topic = "Managed by meolli for bot and me";
    let own = json!({"topic":topic});
    let path = format!("/channels/{HOME}");
    client(&world).change(&path, &own).unwrap();
    furnish(&world, false);
    assert_eq!(world.look("channel"), own);
}

#[test]
fn the_guide_of_a_whole_server_names_the_other_channels() {
    let world = World::start().unwrap();
    furnish(&world, false);
    let target = json!({"guild":GUILD.to_string(),"channel":HOME.to_string(),
        "allowed_users":[PERSON.to_string()],"whole_server":true});
    let target = serde_json::from_value(target).unwrap();
    let discord = DiscordClient::loopback(target, "token", &world.rest_url()).unwrap();
    assert!(
        discord
            .furnish(false)
            .iter()
            .all(|step| step.result.is_ok())
    );
    let [(_, guide)] = world.posts(HOME).try_into().unwrap();
    assert!(
        words(&guide)
            .concat()
            .contains("any other channel of this server")
    );
}
