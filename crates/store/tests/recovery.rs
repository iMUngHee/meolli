use meolli_store::{
    CallbackEffect, CallbackState, Checkpoint, DispatchCommit, Notice, Record, Store,
    SurfaceChange, SurfaceKey,
};
use serde_json::json;
use tempfile::tempdir;

fn gateway(sequence: i64, needs_history: bool) -> Checkpoint {
    Checkpoint {
        session: "session".into(),
        resume_url: "wss://gateway.discord.gg".into(),
        bot: "1".into(),
        sequence,
        needs_history,
    }
}

fn record(origin: &str) -> Record {
    Record {
        origin: origin.into(),
        place: "14".into(),
        body: json!({"example": origin}),
    }
}

#[test]
fn durable_checkpoint_retains_unfinished_history_and_deduplicates_replay() {
    let directory = tempdir().unwrap();
    let db = directory.path().join("state.sqlite");
    {
        let mut store = Store::open(&db).unwrap();
        store
            .commit_dispatch(DispatchCommit {
                checkpoint: Some(&gateway(4, true)),
                ..DispatchCommit::default()
            })
            .unwrap();
    };
    let mut store = Store::open(&db).unwrap();
    assert_eq!(store.checkpoint().unwrap(), Some(gateway(4, true)));
    let item = record("101");
    for (sequence, cursor) in [(5, "101"), (4, "99")] {
        store
            .commit_dispatch(DispatchCommit {
                checkpoint: Some(&gateway(sequence, false)),
                record: Some(&item),
                cursor: Some(("14", cursor)),
                ..DispatchCommit::default()
            })
            .unwrap();
    }
    assert_eq!(store.checkpoint().unwrap(), Some(gateway(5, true)));
    assert_eq!(store.cursor("14").unwrap().as_deref(), Some("101"));
    assert_eq!(store.records(&[], 10).unwrap(), [item]);
    assert!(store.finish_history("session").unwrap());
    store.acknowledge("101").unwrap();
    drop(store);
    let reopened = Store::open(&db).unwrap();
    assert_eq!(reopened.checkpoint().unwrap(), Some(gateway(5, false)));
    assert_eq!(reopened.records(&[], 10).unwrap(), []);
}

#[test]
fn replay_does_not_release_live_messages_ahead_of_archived_history() {
    let directory = tempdir().unwrap();
    let db = directory.path().join("state.sqlite");
    let mut store = Store::open(&db).unwrap();
    let point = gateway(6, true);
    store.buffer_message(&record("204"), &point).unwrap();
    assert_eq!(store.records(&[], 200).unwrap(), []);
    drop(store);
    let mut store = Store::open(&db).unwrap();
    assert_eq!(store.checkpoint().unwrap(), Some(point));
    for id in 100..=204 {
        let id = id.to_string();
        store
            .commit_dispatch(DispatchCommit {
                record: Some(&record(&id)),
                cursor: Some(("14", &id)),
                ..DispatchCommit::default()
            })
            .unwrap();
    }
    assert!(!store.finish_history("session").unwrap());
    store.finish_place_history("14").unwrap();
    assert!(store.finish_history("session").unwrap());
    assert_eq!(store.arrivals(&[], 10).unwrap(), []);
    let expected: Vec<_> = (100..=204).map(|id| record(&id.to_string())).collect();
    assert_eq!(store.records(&[], 200).unwrap(), expected);
    assert_eq!(store.cursor("14").unwrap().as_deref(), Some("204"));
}

#[test]
fn restart_releases_sending_callback_once_and_discards_expired_pending() {
    let directory = tempdir().unwrap();
    let db = directory.path().join("state.sqlite");
    let scope = SurfaceKey {
        owner: "agent".into(),
        place: "14".into(),
        name: "dashboard".into(),
    };
    let effect = CallbackEffect {
        surface: Some(SurfaceChange {
            scope: scope.clone(),
            body: Some(json!({"count": 2})),
        }),
        record: Some(record("interaction-102")),
    };
    {
        let mut store = Store::open(&db).unwrap();
        assert!(store.stage_callback("102", 500, &effect, None).unwrap());
        assert!(store.stage_callback("103", 500, &effect, None).unwrap());
        assert!(store.begin_callback("102", 100).unwrap());
        assert_eq!(store.surfaces().unwrap(), []);
    };
    let mut store = Store::open(&db).unwrap();
    store.recover_callbacks(501).unwrap();
    store.recover_callbacks(502).unwrap();
    assert_eq!(
        store.callback_state("102").unwrap(),
        Some(CallbackState::Released)
    );
    assert_eq!(
        store.callback_state("103").unwrap(),
        Some(CallbackState::Discarded)
    );
    assert_eq!(store.surfaces().unwrap(), [(scope, json!({"count":2}))]);
    assert_eq!(store.records(&[], 10).unwrap(), [record("interaction-102")]);
    assert!(!store.release_callback("102").unwrap());
}

#[test]
fn send_marker_nonce_and_first_body_survive_a_restart() {
    let directory = tempdir().unwrap();
    let db = directory.path().join("state.sqlite");
    let mut store = Store::open(&db).unwrap();
    let initial = store
        .reserve_send("origin", "14", "known-nonce", 101, None)
        .unwrap();
    store
        .stage_send(initial.marker, &json!({"test": "first"}), None)
        .unwrap();
    drop(store);
    let mut store = Store::open(&db).unwrap();
    let saved = store
        .reserve_send("origin", "14", "fresh-nonce", 222, None)
        .unwrap();
    assert_eq!(saved.marker, initial.marker);
    assert_eq!(saved.nonce, "known-nonce");
    assert_eq!(saved.created_ms, 101);
    store
        .stage_send(saved.marker, &json!({"test": "second"}), None)
        .unwrap();
    assert_eq!(store.send(saved.marker).unwrap(), Some(saved));
    store.finish_send(initial.marker, "202", None).unwrap();
    let sent = store.send(initial.marker).unwrap().unwrap();
    assert_eq!(sent.message.as_deref(), Some("202"));
}

fn arrival(place: &str, origin: &str) -> Record {
    Record {
        place: place.into(),
        ..record(origin)
    }
}

#[test]
fn unchecked_messages_wait_in_order_without_holding_back_other_places() {
    let directory = tempdir().unwrap();
    let db = directory.path().join("state.sqlite");
    let mut store = Store::open(&db).unwrap();
    let first = arrival("14", "101");
    let second = arrival("14", "102");
    let other = arrival("15", "103");
    for (sequence, item) in [&first, &second, &other].into_iter().enumerate() {
        store
            .commit_dispatch(DispatchCommit {
                checkpoint: Some(&gateway(i64::try_from(sequence).unwrap(), false)),
                arrival: Some(item),
                ..DispatchCommit::default()
            })
            .unwrap();
    }
    drop(store);
    let mut store = Store::open(&db).unwrap();
    assert_eq!(store.cursor("14").unwrap(), None);
    assert_eq!(store.records(&[], 10).unwrap(), []);
    let skip = ["14".to_owned()];
    assert_eq!(
        store.arrivals(&skip, 1).unwrap(),
        std::slice::from_ref(&other)
    );

    store.accept_arrival(&second).unwrap();
    assert_eq!(store.records(&[], 10).unwrap(), []);
    store.accept_arrival(&first).unwrap();
    assert_eq!(store.records(&[], 10).unwrap(), [first, second]);
    assert_eq!(store.cursor("14").unwrap().as_deref(), Some("102"));

    store.refuse_arrival(&other.origin).unwrap();
    assert_eq!(store.arrivals(&[], 10).unwrap(), []);
    assert_eq!(store.cursor("15").unwrap(), None);
}

#[test]
fn a_finished_place_releases_only_its_own_live_messages() {
    let mut store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let point = gateway(6, true);
    let ready = arrival("14", "204");
    let waiting = arrival("15", "205");
    store.buffer_message(&ready, &point).unwrap();
    store.buffer_message(&waiting, &point).unwrap();
    assert_eq!(store.places().unwrap(), ["14", "15"]);
    store.finish_place_history("14").unwrap();
    assert_eq!(
        store.arrivals(&[], 10).unwrap(),
        std::slice::from_ref(&ready)
    );
    assert!(!store.finish_history("session").unwrap());
    store.finish_place_history("15").unwrap();
    assert!(store.finish_history("session").unwrap());
    assert_eq!(store.arrivals(&[], 10).unwrap(), [ready, waiting]);
}

#[test]
fn the_first_floor_of_a_channel_is_kept() {
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    assert_eq!(store.floor("14", "100").unwrap(), "100");
    assert_eq!(store.floor("14", "200").unwrap(), "100");
    assert_eq!(store.floor("15", "200").unwrap(), "200");
}

#[test]
fn a_version_three_database_keeps_its_messages_and_sends() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("discord.sqlite");
    let old = rusqlite::Connection::open(&path).unwrap();
    for schema in [
        include_str!("../src/schema.sql"),
        include_str!("../src/relay-schema.sql"),
        include_str!("../src/reply-schema.sql"),
    ] {
        old.execute_batch(schema).unwrap();
    }
    old.execute_batch(
        r#"INSERT INTO records (origin, place, body) VALUES ('21', '14', '{"text":"kept"}');
           INSERT INTO sends (origin, place, nonce, created_ms, body)
               VALUES ('staged', '14', 'a', 101, '{}');
           INSERT INTO sends (origin, place, nonce, created_ms) VALUES ('reserved', '14', 'b', 102);
           PRAGMA user_version = 3;"#,
    )
    .unwrap();
    drop(old);

    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.records(&[], 10).unwrap()[0].body["text"], "kept");
    assert_eq!(store.arrivals(&[], 10).unwrap(), []);
    let mut attempted = |origin| {
        store
            .reserve_send(origin, "14", "unused", 999, None)
            .unwrap()
            .attempted_ms
    };
    // An older version did not record whether a staged send was tried, so it counts as tried.
    assert_eq!(attempted("staged"), Some(101));
    assert_eq!(attempted("reserved"), None);
}

#[test]
fn version_seven_keeps_open_rooms_speakers_and_surfaces() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("discord.sqlite");
    let old = rusqlite::Connection::open(&path).unwrap();
    for schema in [
        include_str!("../src/schema.sql"),
        include_str!("../src/relay-schema.sql"),
        include_str!("../src/reply-schema.sql"),
        include_str!("../src/arrival-schema.sql"),
        include_str!("../src/room-schema.sql"),
        include_str!("../src/speaker-schema.sql"),
    ] {
        old.execute_batch(schema).unwrap();
    }
    old.execute_batch(
        r#"ALTER TABLE relay_outgoing DROP COLUMN fallback;
           INSERT INTO rooms (place, owner, origin, closed) VALUES
             ('200','agent','room:first',1),('201','agent','room:second',0);
           INSERT INTO surfaces (owner, place, name, body)
             VALUES ('agent','201','board','{"open":true}');
           INSERT INTO sends (origin, place, nonce, created_ms, message, speaker)
             VALUES ('answer', '201','n',101,'202','agent');
           PRAGMA user_version = 7;"#,
    )
    .unwrap();
    drop(old);
    for _ in 0..2 {
        let store = Store::open(&path).unwrap();
        assert_eq!(store.room_of("agent", None).unwrap().unwrap().place, "201");
        assert_eq!(store.room_members("201", None).unwrap(), ["agent"]);
        assert_eq!(
            store.room_members("200", None).unwrap(),
            Vec::<String>::new()
        );
        assert!(store.room("200").unwrap().unwrap().closed);
        assert_eq!(
            store.speaker_of("201", "202").unwrap().as_deref(),
            Some("agent")
        );
        assert_eq!(store.speaker_of("200", "202").unwrap(), None);
        let surfaces = store.surfaces().unwrap();
        assert_eq!(surfaces[0].0.owner, "agent");
        assert_eq!(surfaces[0].1["open"], true);
    }
}

#[test]
fn a_rejoining_session_cannot_receive_earlier_queued_messages() {
    let dir = tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("discord.sqlite")).unwrap();
    store.open_room("14", "agent", "open", None).unwrap();
    for id in ["first", "again"] {
        store
            .commit_dispatch(DispatchCommit {
                record: Some(&record(id)),
                ..DispatchCommit::default()
            })
            .unwrap();
        let notice = Notice {
            origin: format!("notice:{id}"),
            place: "14".into(),
            text: "joined".into(),
        };
        let address = record(&format!("address:{id}"));
        assert!(
            store
                .join_room("helper", None, 10, &notice, &address)
                .unwrap()
        );
        assert_eq!(store.room_members("14", Some((id, 11))).unwrap(), ["agent"]);
        assert_eq!(
            store
                .room_members("14", Some((&address.origin, 11)))
                .unwrap(),
            ["agent", "helper"]
        );
        if id == "first" {
            store.leave_room("14", "helper").unwrap();
        }
    }
    assert_eq!(
        store
            .room_members("14", Some(("address:first", 11)))
            .unwrap(),
        ["agent"]
    );
}
