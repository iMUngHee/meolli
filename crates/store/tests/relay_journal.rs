use meolli_store::{
    DispatchCommit, IncomingPosition, IncomingState, MailCopy, Notice, Record, RelayIdentity,
    RelayMail, Store,
};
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
        handover: None,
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
    let reserved = store
        .reserve_send("surface", "123", "nonce", 0, None)
        .unwrap();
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
                handover: None,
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
fn the_last_receiver_is_the_last_a_person_wrote_to() {
    let mut store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let identity = RelayIdentity {
        local_store: "local".into(),
        pager_store: "remote".into(),
        link: "link".into(),
    };
    store.install_relay(&identity).unwrap();
    let mut send = |origin: &str, to: &str, body: serde_json::Value| {
        let record = Record {
            origin: origin.into(),
            place: "456".into(),
            body,
        };
        let dispatch = DispatchCommit {
            record: Some(&record),
            ..DispatchCommit::default()
        };
        store.commit_dispatch(dispatch).unwrap();
        let mail = RelayMail {
            origin,
            from: "c456",
            to,
            label: "label",
            body: "body",
            handover: None,
        };
        store.stage_relay_mail(&identity, &mail).unwrap();
    };
    send("101", "first", json!({"text":"a request"}));
    send("102", "second", json!({"text":"another"}));
    send("103", "owner", json!({"to":"owner"}));
    send("104", "nobody", json!({"text":"lost"}));
    store.finish_relay_mail(4, "rejected", 0, None).unwrap();
    assert_eq!(store.last_receiver().unwrap().as_deref(), Some("second"));
}

#[test]
fn a_refused_record_leaves_only_its_notice() {
    let mut store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let record = Record {
        origin: "101".into(),
        place: "456".into(),
        body: json!({"text":"hello"}),
    };
    let dispatch = DispatchCommit {
        record: Some(&record),
        ..DispatchCommit::default()
    };
    store.commit_dispatch(dispatch).unwrap();
    let notice = Notice {
        origin: "refused:101".into(),
        place: "456".into(),
        text: "nobody".into(),
    };
    store.refuse_record("101", &notice).unwrap();
    assert_eq!(store.records(&[], 10).unwrap(), []);
    assert_eq!(store.notices(&[], 10).unwrap().len(), 1);
}

#[test]
fn a_handover_binds_the_thread_together_with_the_mail() {
    let mut store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let identity = RelayIdentity {
        local_store: "local".into(),
        pager_store: "remote".into(),
        link: "link".into(),
    };
    let notice = Notice {
        origin: "receiver:101".into(),
        place: "456".into(),
        text: "agent receives this conversation.".into(),
    };
    let mail = RelayMail {
        origin: "101",
        from: "c456",
        to: "agent",
        label: "label",
        body: "body",
        handover: Some(&notice),
    };
    // Without an identity the mail has no sequence and cannot be stored.
    store.stage_relay_mail(&identity, &mail).unwrap_err();
    assert_eq!(store.thread_receiver("456").unwrap(), None);
    assert_eq!(store.notices(&[], 10).unwrap().len(), 0);

    store.install_relay(&identity).unwrap();
    store.stage_relay_mail(&identity, &mail).unwrap();
    assert_eq!(
        store.thread_receiver("456").unwrap().as_deref(),
        Some("agent")
    );
    assert_eq!(store.notices(&[], 10).unwrap().len(), 1);
}

#[test]
fn copies_survive_restart_without_creating_more_reactions() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("discord.sqlite");
    let mut store = Store::open(&path).unwrap();
    let identity = RelayIdentity {
        local_store: "local".into(),
        pager_store: "remote".into(),
        link: "link".into(),
    };
    store.install_relay(&identity).unwrap();
    store
        .commit_dispatch(DispatchCommit {
            record: Some(&Record {
                origin: "321".into(),
                place: "123".into(),
                body: json!({"text":"hello"}),
            }),
            ..DispatchCommit::default()
        })
        .unwrap();
    let mail = RelayMail {
        origin: "321",
        from: "c123",
        to: "first",
        label: "Owner",
        body: "answer",
        handover: None,
    };
    let copies = ["second", "third"].map(|to| MailCopy {
        to,
        body: "copy",
        to_all: false,
    });
    assert!(store.stage_conversation(&identity, &mail, &copies).unwrap());
    let batch = store.relay_mail(4).unwrap();
    assert_eq!(batch.len(), 3);
    drop(store);
    let mut store = Store::open(&path).unwrap();
    assert!(!store.stage_conversation(&identity, &mail, &copies).unwrap());
    assert_eq!(store.relay_mail(4).unwrap(), batch);
    for seq in 1..=3 {
        store.finish_relay_mail(seq, "sent", 100, None).unwrap();
    }
    store.advance_replies("c123", "third").unwrap();
    let states = store.pending_replies(101, 4).unwrap();
    assert_eq!(states.len(), 1);
    assert_eq!(states[0].desired, "sent");
    store.advance_replies("c123", "first").unwrap();
    assert_eq!(store.pending_replies(101, 4).unwrap()[0].desired, "active");
}
