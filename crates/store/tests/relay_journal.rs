use meolli_store::{IncomingPosition, IncomingState, RelayIdentity, RelayMail, Store};
use serde_json::json;
use tempfile::tempdir;

#[test]
fn outgoing_retry_uses_exactly_the_same_sequence_and_packet() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("state.sqlite");
    let mut store = Store::open(&path).unwrap();
    let identity = RelayIdentity {
        local_store: "local".into(),
        pager_store: "remote".into(),
        link: "link".into(),
    };
    store.install_relay(&identity).unwrap();
    let mail = || RelayMail {
        origin: "source",
        from: "c123",
        to: "agent",
        label: "Owner (Discord)",
        body: "request",
        fallback: None,
    };
    assert!(store.stage_relay_mail(&identity, &mail()).unwrap());
    let packets = store.relay_mail(10).unwrap();
    assert_eq!(packets[0]["link"]["seq"], json!(1));
    drop(store);
    let mut store = Store::open(&path).unwrap();
    assert!(!store.stage_relay_mail(&identity, &mail()).unwrap());
    assert_eq!(store.relay_mail(10).unwrap(), packets);
    store.finish_relay_mail(1, "duplicate", 0, None).unwrap();
    assert_eq!(
        store.relay_mail(10).unwrap(),
        Vec::<serde_json::Value>::new()
    );
}

#[test]
fn rebind_retains_finished_origin_without_accepting_gap_or_conflicting_payload() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("state.sqlite");
    let mut store = Store::open(&path).unwrap();
    let first = position("old", 1, 100);
    assert_eq!(
        store.begin_incoming(&first, "content").unwrap(),
        IncomingState::Pending
    );
    assert_eq!(
        store
            .begin_incoming(&position("old", 2, 101), "other")
            .unwrap(),
        IncomingState::Gap
    );
    store.finish_relay_part(&first, 1).unwrap();
    store.finish_incoming(&first, "imported").unwrap();
    drop(store);
    let mut store = Store::open(&path).unwrap();
    let rebound = position("new", 1, 100);
    assert_eq!(
        store.begin_incoming(&rebound, "changed").unwrap(),
        IncomingState::Conflict
    );
    assert_eq!(
        store.begin_incoming(&rebound, "content").unwrap(),
        IncomingState::Finished("imported".into())
    );
    assert!(store.relay_part_done(&rebound, 1).unwrap());
    assert_eq!(
        store
            .begin_incoming(&position("new", 2, 101), "other")
            .unwrap(),
        IncomingState::Pending
    );
}

fn position(link: &str, sequence: i64, origin: i64) -> IncomingPosition {
    IncomingPosition {
        link: link.into(),
        sequence,
        source_store: "pager".into(),
        origin,
    }
}

#[test]
fn saved_projection_and_part_survive_restart_together() {
    use meolli_store::{Projection, SurfaceChange, SurfaceKey};

    let directory = tempdir().unwrap();
    let path = directory.path().join("state.sqlite");
    let mut store = Store::open(&path).unwrap();
    let position = position("link", 1, 100);
    store.begin_incoming(&position, "body").unwrap();
    let reserved = store.reserve_send("surface", "123", "nonce", 0).unwrap();
    let surface = SurfaceKey {
        owner: "agent".into(),
        place: "123".into(),
        name: "board".into(),
    };
    store
        .stage_projections(
            &[Projection {
                surface: SurfaceChange {
                    scope: surface.clone(),
                    body: Some(json!({"revision": 1})),
                },
                send: Some((reserved.marker, json!({"flags": 32768}))),
            }],
            Some((&position, 1)),
        )
        .unwrap();

    let store = Store::open(&path).unwrap();
    assert!(store.relay_part_done(&position, 1).unwrap());
    assert_eq!(
        store.surfaces().unwrap(),
        vec![(surface, json!({"revision": 1}))]
    );
    assert_eq!(
        store
            .send(reserved.marker)
            .unwrap()
            .unwrap()
            .body
            .as_deref(),
        Some(r#"{"flags":32768}"#)
    );
}

#[test]
fn reply_status_tracks_only_the_intended_receivers_activity() {
    use meolli_store::{DispatchCommit, Record};

    let mut store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let identity = RelayIdentity {
        local_store: "local".into(),
        pager_store: "remote".into(),
        link: "link".into(),
    };
    store.install_relay(&identity).unwrap();
    store
        .commit_dispatch(DispatchCommit {
            record: Some(&Record {
                origin: "123".into(),
                place: "456".into(),
                body: json!({"text":"hello"}),
            }),
            ..DispatchCommit::default()
        })
        .unwrap();
    store
        .stage_relay_mail(
            &identity,
            &RelayMail {
                origin: "123",
                from: "c123",
                to: "owner",
                label: "member",
                body: "hello",
                fallback: None,
            },
        )
        .unwrap();
    store.finish_relay_mail(1, "sent", 100, None).unwrap();
    assert_eq!(store.pending_replies(100, 1).unwrap()[0].desired, "sent");
    store.save_reply("123", Some("sent"), 0).unwrap();
    assert!(store.pending_replies(600_099, 1).unwrap().is_empty());
    assert_eq!(
        store.pending_replies(600_100, 1).unwrap()[0].desired,
        "waiting"
    );
    store.advance_replies("c123", "other").unwrap();
    assert_eq!(
        store.pending_replies(600_100, 1).unwrap()[0].desired,
        "waiting"
    );
    store.advance_replies("c123", "owner").unwrap();
    assert_eq!(
        store.pending_replies(600_100, 1).unwrap()[0].desired,
        "active"
    );
}

#[test]
fn refused_mail_goes_once_to_its_fallback_under_a_new_sequence() {
    let mut store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let identity = RelayIdentity {
        local_store: "local".into(),
        pager_store: "remote".into(),
        link: "link".into(),
    };
    store.install_relay(&identity).unwrap();
    let mail = |origin, fallback| RelayMail {
        origin,
        from: "c123",
        to: "https",
        label: "Owner (Discord)",
        body: "https://example.com",
        fallback,
    };
    store
        .stage_relay_mail(&identity, &mail("101", Some("agent")))
        .unwrap();
    store
        .stage_relay_mail(&identity, &mail("102", None))
        .unwrap();

    assert!(store.readdress_relay_mail(1).unwrap());
    assert!(!store.readdress_relay_mail(2).unwrap());
    store.finish_relay_mail(2, "rejected", 0, None).unwrap();
    let waiting = store.relay_mail(10).unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0]["to"], "agent");
    assert_eq!(waiting[0]["body"], "https://example.com");
    assert_eq!(waiting[0]["link"]["seq"], 3);
    assert_eq!(waiting[0]["origin"]["id"], 3);
    assert!(!store.readdress_relay_mail(3).unwrap());
}
