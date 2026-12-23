use meolli_discord_fake::{FakeDiscord, Reply};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use super::{PROVISION, Setup, SetupTarget, USE_CHANNEL, setup_target};
use crate::{DiscordClient, Error, Snowflake, Target, VIEW_CHANNEL};

fn reply(method: Method, target: &str, status: StatusCode, body: Value) -> Reply {
    Reply {
        method,
        target: target.into(),
        status,
        headers: reqwest::header::HeaderMap::new(),
        body: Some(body),
    }
}

fn get(target: &str, body: Value) -> Reply {
    reply(Method::GET, target, StatusCode::OK, body)
}

fn guild() -> Value {
    json!({"id":"10","owner_id":"12","roles":[{"id":"10","permissions":"0"}]})
}

fn preflight() -> [Reply; 3] {
    [
        get("/applications/@me", json!({"id":"20","flags":524_288})),
        get("/users/@me", json!({"id":"13"})),
        get("/guilds/10", guild()),
    ]
}

fn private_channel() -> Value {
    json!({
        "id":"14","guild_id":"10","type":0,
        "permission_overwrites":[
            {"id":"10","type":0,"allow":"0","deny":VIEW_CHANNEL.to_string()},
            {"id":"13","type":1,"allow":USE_CHANNEL.to_string(),"deny":"0"},
            {"id":"12","type":1,"allow":VIEW_CHANNEL.to_string(),"deny":"0"}
        ]
    })
}

fn verified_channel(permissions: u64) -> [Reply; 3] {
    [
        get("/guilds/10", guild()),
        get("/channels/14", private_channel()),
        get(
            "/channels/14/permissions/member/13",
            json!({"permissions":permissions.to_string()}),
        ),
    ]
}

fn client(endpoint: &str, existing: bool) -> DiscordClient {
    client_for(endpoint, existing, Some("10".parse().unwrap()))
}

fn client_for(endpoint: &str, existing: bool, guild: Option<Snowflake>) -> DiscordClient {
    let requested = SetupTarget {
        whole_server: None,
        guild,
        allowed_users: vec![],
        own_server: false,
    };
    let saved = existing.then(|| {
        serde_json::from_value::<Target>(
            json!({"guild":"10","channel":"14","allowed_users":["12"]}),
        )
        .unwrap()
    });
    let (target, _) = setup_target(saved, requested).unwrap();
    DiscordClient::at(target, "fake-bot-token", endpoint).unwrap()
}

#[tokio::test]
async fn accepted_create_with_lost_reply_reuses_private_channel() {
    let mut replies = Vec::from(preflight());
    replies.extend([
        get("/guilds/10/channels", json!([])),
        get(
            "/guilds/10/permissions/member/13",
            json!({"permissions":PROVISION.to_string()}),
        ),
        reply(
            Method::POST,
            "/guilds/10/channels",
            StatusCode::BAD_GATEWAY,
            json!({}),
        ),
        get(
            "/guilds/10/channels",
            json!([{"id":"14","topic":"Managed by meolli for bot 13"}]),
        ),
    ]);
    replies.extend(verified_channel(USE_CHANNEL));
    replies.extend(preflight());
    replies.extend(verified_channel(USE_CHANNEL));
    let server = FakeDiscord::start(replies, []).await.unwrap();
    let endpoint = server.rest_url();
    tokio::task::spawn_blocking(move || {
        let Setup::Create(create) = client(&endpoint, false)
            .inspect_setup(false, false)
            .unwrap()
        else {
            panic!("expected private channel creation");
        };
        let body = create.channel_request();
        assert_eq!(
            body["permission_overwrites"][0],
            json!({
                "id":"10","type":0,"allow":"0","deny":VIEW_CHANNEL.to_string()
            })
        );
        assert_eq!(body["permission_overwrites"][1]["id"], "13");
        assert_eq!(body["permission_overwrites"][2]["id"], "12");
        let target = create.create().unwrap();
        assert_eq!(target.channel_id().to_string(), "14");
        let Setup::Ready(reused) = client(&endpoint, true).inspect_setup(true, false).unwrap()
        else {
            panic!("expected verified existing channel");
        };
        assert_eq!(reused.channel_id(), target.channel_id());
    })
    .await
    .unwrap();
    server.verify().unwrap();
}

#[tokio::test]
async fn existing_private_channel_without_history_is_rejected() {
    let mut replies = Vec::from(preflight());
    replies.extend(verified_channel(USE_CHANNEL & !(1 << 16)));
    replies.push(get(
        "/guilds/10/permissions/member/13",
        json!({"permissions":PROVISION.to_string()}),
    ));
    let server = FakeDiscord::start(replies, []).await.unwrap();
    let endpoint = server.rest_url();
    tokio::task::spawn_blocking(move || {
        assert!(matches!(
            client(&endpoint, true).inspect_setup(true, false),
            Err(Error::SetupPermissions(message)) if message == "READ_MESSAGE_HISTORY"
        ));
    })
    .await
    .unwrap();
    server.verify().unwrap();
}

#[tokio::test]
async fn missing_membership_offers_guild_locked_invite() {
    let [app, actor, _] = preflight();
    let replies = [
        app,
        actor,
        reply(
            Method::GET,
            "/guilds/10",
            StatusCode::NOT_FOUND,
            json!({"code":10004}),
        ),
    ];
    let server = FakeDiscord::start(replies, []).await.unwrap();
    let endpoint = server.rest_url();
    tokio::task::spawn_blocking(move || {
        let Setup::Invite { url, .. } = client(&endpoint, false)
            .inspect_setup(false, false)
            .unwrap()
        else {
            panic!("expected invite");
        };
        assert!(url.contains("client_id=20&guild_id=10&disable_guild_select=true&scope=bot"));
        assert_eq!(PROVISION & (1 << 3), 0);
    })
    .await
    .unwrap();
}

async fn inspect_without_guild(replies: Vec<Reply>) -> Result<Setup, Error> {
    let server = FakeDiscord::start(replies, []).await.unwrap();
    let endpoint = server.rest_url();
    let found = tokio::task::spawn_blocking(move || {
        client_for(&endpoint, false, None).inspect_setup(false, false)
    })
    .await
    .unwrap();
    server.verify().unwrap();
    found
}

#[tokio::test]
async fn the_only_server_is_used() {
    let [app, actor, guild] = preflight();
    let mut replies = vec![
        app,
        actor,
        get("/users/@me/guilds", json!([{"id":"10","name":"Home"}])),
        guild,
        get(
            "/guilds/10/channels",
            json!([{"id":"14","topic":"Managed by meolli for bot 13"}]),
        ),
    ];
    replies.extend(verified_channel(USE_CHANNEL));
    let Setup::Ready(target) = inspect_without_guild(replies).await.unwrap() else {
        panic!("expected the existing channel");
    };
    assert_eq!(target.guild.to_string(), "10");
    assert_eq!(target.channel_id().to_string(), "14");
}

#[tokio::test]
async fn an_older_channel_of_the_bot_asks_for_the_newer_permissions() {
    let old = USE_CHANNEL & !(super::MANAGE_WEBHOOKS | super::PIN_MESSAGES);
    let mut replies = Vec::from(preflight());
    replies.push(get(
        "/guilds/10/channels",
        json!([{"id":"14","topic":"Managed by meolli for bot 13"}]),
    ));
    replies.extend(verified_channel(old));
    let granted = json!({"permissions":old.to_string()});
    replies.push(get("/guilds/10/permissions/member/13", granted));
    let server = FakeDiscord::start(replies, []).await.unwrap();
    let endpoint = server.rest_url();
    let found =
        tokio::task::spawn_blocking(move || client(&endpoint, false).inspect_setup(false, false))
            .await
            .unwrap();
    let Setup::Invite { reason, .. } = found.unwrap() else {
        panic!("expected invite");
    };
    let reason = reason.unwrap();
    assert!(reason.contains("MANAGE_WEBHOOKS, PIN_MESSAGES"));
    server.verify().unwrap();
}

#[tokio::test]
async fn a_bot_without_a_server_is_invited_to_any() {
    let [app, actor, _] = preflight();
    let replies = vec![app, actor, get("/users/@me/guilds", json!([]))];
    let Setup::Invite { url, .. } = inspect_without_guild(replies).await.unwrap() else {
        panic!("expected invite");
    };
    assert!(url.contains("client_id=20&scope=bot"));
}

#[tokio::test]
async fn several_servers_need_a_choice() {
    let [app, actor, _] = preflight();
    let servers = json!([{"id":"10","name":"Home"},{"id":"11","name":"Work"}]);
    let replies = vec![app, actor, get("/users/@me/guilds", servers)];
    let error = inspect_without_guild(replies)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("--guild"));
    assert!(error.contains("10 \"Home\"") && error.contains("11 \"Work\""));
}

#[tokio::test]
async fn missing_message_content_intent_is_turned_on() {
    let [_, actor, guild] = preflight();
    let app = |method, flags: u64| {
        reply(
            method,
            "/applications/@me",
            StatusCode::OK,
            json!({"id":"20","flags":flags}),
        )
    };
    let mut replies = vec![
        app(Method::GET, 1 << 23),
        actor,
        guild,
        app(Method::PATCH, 1 << 23 | 1 << 19),
    ];
    replies.extend(verified_channel(USE_CHANNEL));
    let server = FakeDiscord::start(replies, []).await.unwrap();
    let endpoint = server.rest_url();
    let found = tokio::task::spawn_blocking(move || {
        client(&endpoint, true).inspect_setup(true, false).unwrap()
    })
    .await
    .unwrap();
    assert!(matches!(found, Setup::Ready(_)));
    server.verify().unwrap();
    assert_eq!(server.bodies()[3], json!({"flags": 1 << 23 | 1 << 19}));
}

#[tokio::test]
async fn a_refused_intent_change_names_the_manual_step() {
    let [_, actor, guild] = preflight();
    let replies = vec![
        get("/applications/@me", json!({"id":"20","flags":0})),
        actor,
        guild,
        reply(
            Method::PATCH,
            "/applications/@me",
            StatusCode::BAD_REQUEST,
            json!({"code":50035}),
        ),
    ];
    let server = FakeDiscord::start(replies, []).await.unwrap();
    let endpoint = server.rest_url();
    let error = tokio::task::spawn_blocking(move || {
        client(&endpoint, true)
            .inspect_setup(true, false)
            .unwrap_err()
    })
    .await
    .unwrap();
    server.verify().unwrap();
    assert!(error.to_string().contains("Bot page"));
}

#[test]
fn a_configuration_that_names_agents_still_loads() {
    let target: Target = serde_json::from_str(
        r#"{"guild":"10","channel":"14","allowed_users":["11"],"default_agent":"owner","allowed_agents":["helper"]}"#,
    )
    .unwrap();
    assert_eq!(target.channel_id().to_string(), "14");
}

#[tokio::test]
async fn an_older_installation_is_asked_for_the_missing_permissions_once() {
    let earlier = USE_CHANNEL & !(1 << 29 | 1 << 51);
    let mut replies = Vec::from(preflight());
    replies.extend(verified_channel(earlier));
    let guild = |permissions: u64| {
        get(
            "/guilds/10/permissions/member/13",
            json!({"permissions":permissions.to_string()}),
        )
    };
    replies.push(guild(earlier));
    replies.extend(preflight());
    replies.extend(verified_channel(USE_CHANNEL));
    replies.push(guild(PROVISION));
    replies.extend(preflight());
    replies.extend(verified_channel(USE_CHANNEL));
    replies.push(guild(PROVISION | 1 << 5));
    let server = FakeDiscord::start(replies, []).await.unwrap();
    let endpoint = server.rest_url();
    tokio::task::spawn_blocking(move || {
        let inspect = |own_server| {
            client(&endpoint, true)
                .inspect_setup(true, own_server)
                .unwrap()
        };
        let Setup::Invite { url, reason } = inspect(false) else {
            panic!("expected an invite");
        };
        assert!(reason.unwrap().ends_with("MANAGE_WEBHOOKS, PIN_MESSAGES"));
        assert!(url.ends_with(&format!("permissions={PROVISION}")));
        let Setup::Invite { url, .. } = inspect(true) else {
            panic!("expected an invite for the server's name");
        };
        assert!(url.ends_with(&format!("permissions={}", PROVISION | 1 << 5)));
        assert!(matches!(inspect(true), Setup::Ready(_)));
    })
    .await
    .unwrap();
    server.verify().unwrap();
}

#[tokio::test]
async fn the_channel_of_another_bot_is_not_taken_over() {
    let topic = "Talking with agents from afar.";
    let entry = |bot: &str| json!([{"id":bot,"type":1,"allow":USE_CHANNEL.to_string(),"deny":"0"}]);
    let mut replies = Vec::from(preflight());
    replies.push(get(
        "/guilds/10/channels",
        json!([{"id":"15","topic":topic,"permission_overwrites":entry("16")},
               {"id":"14","topic":topic,"permission_overwrites":entry("13")}]),
    ));
    replies.extend(verified_channel(USE_CHANNEL));
    let server = FakeDiscord::start(replies, []).await.unwrap();
    let endpoint = server.rest_url();
    let found = tokio::task::spawn_blocking(move || {
        client(&endpoint, false)
            .inspect_setup(false, false)
            .unwrap()
    })
    .await
    .unwrap();
    server.verify().unwrap();
    assert!(matches!(found, Setup::Ready(target) if target.channel_id().to_string() == "14"));
}

/// Inspects a saved installation after a request to widen, narrow or keep what it serves.
async fn inspect_saved(replies: Vec<Reply>, saved: bool, wanted: Option<bool>) -> Setup {
    let server = FakeDiscord::start(replies, []).await.unwrap();
    let endpoint = server.rest_url();
    let found = tokio::task::spawn_blocking(move || {
        let target: Target = serde_json::from_value(json!({
            "guild":"10","channel":"14","allowed_users":["12"],"whole_server":saved}))
        .unwrap();
        let requested = SetupTarget {
            whole_server: wanted,
            ..SetupTarget::default()
        };
        let (target, _) = setup_target(Some(target), requested).unwrap();
        DiscordClient::at(target, "fake-bot-token", &endpoint)
            .unwrap()
            .inspect_setup(true, false)
    })
    .await
    .unwrap();
    server.verify().unwrap();
    found.unwrap()
}

#[tokio::test]
async fn a_server_is_opened_only_when_asked_and_stays_open() {
    let mut administered = Vec::from(preflight());
    administered[2] = get(
        "/guilds/10",
        json!({"id":"10","owner_id":"12","roles":[
            {"id":"10","permissions":"0"},{"id":"13","permissions":"8"}]}),
    );
    // The home channel may be open to others, and an administrator needs no other permission.
    administered.push(get(
        "/channels/14",
        json!({"id":"14","guild_id":"10","type":0,"permission_overwrites":[]}),
    ));
    administered.push(get(
        "/channels/14/permissions/member/13",
        json!({"permissions":"8"}),
    ));
    let whole = |setup: Setup| {
        let Setup::Ready(target) = setup else {
            panic!("expected a finished setup");
        };
        serde_json::to_value(target).unwrap()["whole_server"] == true
    };
    let again: Vec<_> = administered
        .iter()
        .map(|reply| get(&reply.target, reply.body.clone().unwrap()))
        .collect();
    assert!(whole(inspect_saved(administered, false, Some(true)).await));
    assert!(whole(inspect_saved(again, true, None).await));

    let private = || {
        let mut replies = Vec::from(preflight());
        replies.extend(verified_channel(USE_CHANNEL));
        // The bot's own role opens the channel to nobody else.
        for reply in &mut replies {
            if reply.target == "/guilds/10" {
                reply.body.as_mut().unwrap()["roles"] = json!([{"id":"10","permissions":"0"},
                    {"id":"13","permissions":"8","tags":{"bot_id":"13"}}]);
            }
        }
        replies
    };
    assert!(!whole(inspect_saved(private(), false, None).await));
    assert!(!whole(inspect_saved(private(), true, Some(false)).await));
}
