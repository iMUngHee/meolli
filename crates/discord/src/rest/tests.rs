use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use meolli_discord_fake::{FakeDiscord, Reply, validate_reply};
use reqwest::header::HeaderMap;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use super::CallbackOutcome;
use crate::{DiscordClient, Error, Receipt, Target};

fn reply(method: Method, target: &str, status: StatusCode, body: Value) -> Reply {
    Reply {
        method,
        target: target.to_owned(),
        status,
        headers: HeaderMap::new(),
        body: Some(body),
    }
}

fn client(endpoint: &str) -> DiscordClient {
    let target: Target = serde_json::from_value(json!({
        "guild":"10","channel":"11","allowed_users":["12"],
    }))
    .unwrap();
    DiscordClient::at(target, "fake-bot-token", endpoint).unwrap()
}

fn private_thread() -> [Reply; 4] {
    [
        reply(
            Method::GET,
            "/channels/19",
            StatusCode::OK,
            json!({"id":"19","guild_id":"10","parent_id":"11","type":11}),
        ),
        reply(
            Method::GET,
            "/users/@me",
            StatusCode::OK,
            json!({"id":"13"}),
        ),
        reply(
            Method::GET,
            "/guilds/10",
            StatusCode::OK,
            json!({"id":"10","owner_id":"12","roles":[{"id":"10","permissions":"0"}]}),
        ),
        reply(
            Method::GET,
            "/channels/11",
            StatusCode::OK,
            json!({"id":"11","guild_id":"10","type":0,"permission_overwrites":[
                {"id":"10","type":0,"allow":"0","deny":"1024"},
            ]}),
        ),
    ]
}

async fn post_and_edit(patched_reply_id: &str) -> (Receipt, Result<Receipt, Error>) {
    let mut replies = Vec::from(private_thread());
    replies.push(reply(
        Method::POST,
        "/channels/19/messages",
        StatusCode::OK,
        json!({"id":"20","channel_id":"19"}),
    ));
    replies.extend(private_thread());
    replies.extend([
        reply(
            Method::GET,
            "/users/@me",
            StatusCode::OK,
            json!({"id":"13"}),
        ),
        reply(
            Method::GET,
            "/channels/19/messages/20",
            StatusCode::OK,
            json!({"id":"20","channel_id":"19","author":{"id":"13"},"components":[
                {"id":7,"type":10,"content":"Created"},
            ]}),
        ),
    ]);
    replies.extend(private_thread());
    replies.push(reply(
        Method::PATCH,
        "/channels/19/messages/20",
        StatusCode::OK,
        json!({"id":patched_reply_id,"channel_id":"19"}),
    ));

    let server = FakeDiscord::start(replies, []).await.unwrap();
    let endpoint = server.rest_url();
    let result = tokio::task::spawn_blocking(move || {
        let client = client(&endpoint);
        let thread = "19".parse().unwrap();
        let body = json!({"flags":32768,"components":[{"id":7,"type":10,"content":"Created"}]});
        let receipt = client.post_in(thread, &body, "threadnonce").unwrap();
        let current = client.editable_in(thread, receipt.id).unwrap();
        assert_eq!(current.marker(), 7);
        let mut updated = current.body().clone();
        updated["components"][0]["content"] = json!("Edited");
        let edited = client.edit(&current, &updated);
        (receipt, edited)
    })
    .await
    .unwrap();

    server.verify().unwrap();
    result
}

#[tokio::test]
async fn public_thread_post_and_patch_keep_the_same_message_id() {
    let (created, edited) = post_and_edit("20").await;
    assert_eq!(created.id.to_string(), "20");
    assert_eq!(edited.unwrap().id, created.id);
}

#[tokio::test]
async fn public_thread_patch_refuses_a_different_message_id() {
    let (_, edited) = post_and_edit("21").await;
    assert!(matches!(edited, Err(Error::InvalidResponse)));
}

#[tokio::test]
async fn callback_distinguishes_already_acknowledged_from_expired() {
    let server = FakeDiscord::start(
        [
            reply(
                Method::POST,
                "/interactions/30/synthetic-token/callback",
                StatusCode::BAD_REQUEST,
                json!({"code":40060,"message":"Interaction has already been acknowledged."}),
            ),
            reply(
                Method::POST,
                "/interactions/31/synthetic-token/callback",
                StatusCode::NOT_FOUND,
                json!({"code":10062,"message":"Unknown interaction"}),
            ),
        ],
        [],
    )
    .await
    .unwrap();
    let endpoint = server.rest_url();
    let outcomes = tokio::task::spawn_blocking(move || {
        let client = client(&endpoint);
        ["30", "31"].map(|id| {
            client
                .callback(
                    id.parse().unwrap(),
                    "synthetic-token",
                    &json!({"type":6}),
                    Instant::now() + Duration::from_secs(3),
                )
                .unwrap()
        })
    })
    .await
    .unwrap();

    assert_eq!(
        outcomes,
        [CallbackOutcome::Accepted, CallbackOutcome::Expired]
    );
    server.verify().unwrap();
}

#[test]
fn gateway_info_matches_pinned_openapi() {
    let Some(root) = std::env::var_os("MEOLLI_DISCORD_OPENAPI") else {
        // The repository gate supplies the pinned checkout. Standalone crate tests can run without it.
        return;
    };
    let spec = PathBuf::from(root).join("specs/openapi.json");
    let document: Value = serde_json::from_slice(&fs::read(&spec).unwrap()).unwrap();
    let mut fixture = json!({
        "url": "wss://gateway.discord.gg",
        "shards": 1,
        "session_start_limit": {
            "total": 1000,
            "remaining": 999,
            "reset_after": 86_400_000,
            "max_concurrency": 1
        }
    });
    validate_reply(&document, "get", "/gateway/bot", 200, &fixture).unwrap();

    fixture["session_start_limit"]
        .as_object_mut()
        .unwrap()
        .remove("remaining")
        .unwrap();
    let error = validate_reply(&document, "get", "/gateway/bot", 200, &fixture).unwrap_err();
    assert!(error.contains("remaining"), "{error}");
}
