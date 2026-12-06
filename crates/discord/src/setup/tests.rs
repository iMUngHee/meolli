use meolli_discord_fake::{FakeDiscord, Reply};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use super::{PROVISION, Setup, SetupTarget, USE_CHANNEL, setup_target};
use crate::{DiscordClient, Error, Target, VIEW_CHANNEL};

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

fn verified_channel(permissions: u64) -> [Reply; 4] {
    [
        get("/users/@me", json!({"id":"13"})),
        get("/guilds/10", guild()),
        get("/channels/14", private_channel()),
        get(
            "/channels/14/permissions/member/13",
            json!({"permissions":permissions.to_string()}),
        ),
    ]
}

fn client(endpoint: &str, existing: bool) -> DiscordClient {
    let requested = SetupTarget {
        guild: Some("10".parse().unwrap()),
        default_agent: Some("owner".into()),
        allowed_users: vec![],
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
        let Setup::Create(create) = client(&endpoint, false).inspect_setup(false).unwrap() else {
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
        assert_eq!(target.default_agent(), Some("owner"));
        let Setup::Ready(reused) = client(&endpoint, true).inspect_setup(true).unwrap() else {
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
            client(&endpoint, true).inspect_setup(true),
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
        let Setup::Invite { url, .. } = client(&endpoint, false).inspect_setup(false).unwrap()
        else {
            panic!("expected invite");
        };
        assert!(url.contains("client_id=20&guild_id=10&disable_guild_select=true&scope=bot"));
        assert_eq!(PROVISION & (1 << 3), 0);
    })
    .await
    .unwrap();
}
