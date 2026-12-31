use meolli_discord_fake::world::{ELSEWHERE, Fault, GUILD, HOME, PERSON, World, direct};
use serde_json::json;

use super::{ChannelKind, same_name};
use crate::{DiscordClient, Error, Snowflake};

fn client(world: &World, whole_server: bool) -> DiscordClient {
    let target = json!({"guild":GUILD.to_string(),"channel":HOME.to_string(),
        "allowed_users":[PERSON.to_string()],"whole_server":whole_server});
    let target = serde_json::from_value(target).unwrap();
    DiscordClient::loopback(target, "token", &world.rest_url()).unwrap()
}

fn id(number: u64) -> Snowflake {
    number.to_string().parse().unwrap()
}

#[test]
fn a_whole_server_holds_every_conversation_in_it() {
    let world = World::start().unwrap();
    let kinds = [
        (0, Some(ChannelKind::Text)),
        (2, Some(ChannelKind::Chat)),
        (4, None),
        (5, Some(ChannelKind::Text)),
        (13, Some(ChannelKind::Chat)),
        (15, None),
        (16, None),
    ];
    for (kind, _) in kinds {
        world.add_channel(50 + u64::from(kind), kind, "channel");
    }
    world.add_thread_in(65, 70);
    let discord = client(&world, true);
    for (kind, expected) in kinds {
        let found = discord.verify_place(id(50 + u64::from(kind)));
        assert_eq!(found.ok(), expected, "type {kind}");
    }
    assert_eq!(
        discord.verify_place(id(70)).unwrap(),
        ChannelKind::Thread,
        "a forum post"
    );
    assert_eq!(discord.channel_of(id(70)).unwrap(), id(65));
    discord.verify_place(id(direct(PERSON))).unwrap();
    assert!(matches!(
        discord.verify_place(id(direct(99))),
        Err(Error::Privacy(_))
    ));
}

#[test]
fn a_home_channel_alone_serves_nothing_else() {
    let world = World::start().unwrap();
    world.add_thread_in(ELSEWHERE, 70);
    world.add_thread(71);
    let discord = client(&world, false);
    for outside in [ELSEWHERE, 70] {
        assert!(matches!(
            discord.verify_place(id(outside)),
            Err(Error::Outside(_))
        ));
    }
    discord.verify_place(id(71)).unwrap();
    world.set_public(true, false);
    discord.verify_place(id(71)).unwrap_err();
    client(&world, true).verify_place(id(71)).unwrap();
}

#[test]
fn a_known_place_is_not_looked_up_again() {
    let world = World::start().unwrap();
    let discord = client(&world, true);
    world.add_thread_in(ELSEWHERE, 70);
    assert_eq!(discord.active_threads().unwrap().len(), 1);
    world.clear_seen();
    discord.verify_place(id(70)).unwrap();
    assert!(world.seen().is_empty());
    world.delete_thread(70, false);
    assert!(discord.verify_again(id(70)).unwrap_err().is_missing());
}

#[test]
fn each_channel_has_its_own_webhook() {
    let world = World::start().unwrap();
    world.add_thread_in(ELSEWHERE, 70);
    world.add_thread(71);
    let discord = client(&world, true);
    let body = json!({"components":[{"id":7,"type":10,"content":"Hello"}]});
    for place in [HOME, 71, ELSEWHERE, 70] {
        let voice = discord.voice(id(place), "agent").unwrap();
        let sent = discord.speak_in(id(place), &body, &voice).unwrap();
        discord.edit_spoken(id(place), sent.id, 7, &body).unwrap();
        assert_eq!(world.speakers(place), ["agent"]);
    }
    let created = world
        .seen()
        .into_iter()
        .filter(|seen| seen.method == "POST" && seen.target.ends_with("/webhooks"));
    assert_eq!(created.count(), 2);

    // A failure in one channel leaves the other's webhook known.
    world.fault(Fault::refuse("POST", "/webhooks/", 404, 10_015).times(1));
    let voice = discord.voice(id(ELSEWHERE), "agent").unwrap();
    discord.speak_in(id(ELSEWHERE), &body, &voice).unwrap_err();
    world.clear_seen();
    discord.voice(id(HOME), "agent").unwrap();
    assert!(
        world
            .seen()
            .iter()
            .all(|seen| !seen.target.ends_with("/webhooks"))
    );
}

#[test]
fn a_thread_starts_only_where_discord_has_threads() {
    let world = World::start().unwrap();
    world.add_channel(52, 2, "Lounge");
    let discord = client(&world, true);
    let started = discord.create_thread(id(ELSEWHERE), id(80), "A topic", 60);
    assert_eq!(started.unwrap(), id(80));
    assert_eq!(discord.channel_of(id(80)).unwrap(), id(ELSEWHERE));
    discord
        .create_thread(id(52), id(81), "A topic", 60)
        .unwrap_err();
    let alone = client(&world, false);
    alone
        .create_thread(id(ELSEWHERE), id(82), "A topic", 60)
        .unwrap_err();
}

#[test]
fn private_threads_are_listed_with_and_without_the_right_to_manage_them() {
    let world = World::start().unwrap();
    // The fake lists two joined threads at a time.
    for thread in [70, 71, 72] {
        world.add_private_thread(ELSEWHERE, thread);
        world.archive_thread(thread);
    }
    let discord = client(&world, true);
    let listed = || {
        let threads = discord.archived_threads(id(ELSEWHERE), "private");
        let mut ids: Vec<_> = threads.unwrap().iter().map(|thread| thread.id).collect();
        ids.sort_unstable();
        ids
    };
    let expected = [id(70), id(71), id(72)];
    assert_eq!(listed(), expected);
    let managed = format!("/channels/{ELSEWHERE}/threads/archived/private");
    world.fault(Fault::refuse("GET", managed, 403, 50_013));
    assert_eq!(listed(), expected);
}

#[test]
fn a_private_thread_belongs_to_the_opened_server_and_not_to_the_home_channel() {
    let world = World::start().unwrap();
    world.add_thread(70);
    world.add_private_thread(HOME, 71);
    let discord = client(&world, true);
    discord.active_threads().unwrap();
    for (place, at_home) in [(HOME, true), (70, true), (71, false), (ELSEWHERE, false)] {
        assert_eq!(discord.is_at_home(id(place)).unwrap(), at_home, "{place}");
    }
}

#[test]
fn a_place_is_private_when_it_has_no_more_readers_than_the_home_channel() {
    let world = World::start().unwrap();
    world.add_thread(70);
    world.add_channel(80, 0, "project");
    world.restrict_channel(80);
    world.add_thread_in(80, 81);
    world.add_thread_in(ELSEWHERE, 82);
    let discord = client(&world, true);
    let places = [
        (HOME, true),
        (70, true),
        (80, true),
        (81, true),
        (ELSEWHERE, false),
        (82, false),
    ];
    for (place, private) in places {
        let found = discord.is_private_as_home(id(place)).unwrap();
        assert_eq!(found, private, "{place}");
    }
}

#[test]
fn names_match_as_discord_writes_them() {
    assert!(same_name("Big Project", "big-project"));
    assert!(same_name("big_project", "big-project"));
    assert!(same_name("한글 채널", "한글-채널"));
    assert!(!same_name("big", "big-project"));
    assert!(!same_name("!", "?"));
    assert!(same_name("🎉", "🎉"));
    assert!(!same_name("🎉", "party"));
}
