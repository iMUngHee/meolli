use meolli_store::{
    CallbackEffect, CallbackState, Checkpoint, DispatchCommit, Record, Store, SurfaceChange,
    SurfaceKey,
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
            })
            .unwrap();
    }
    assert_eq!(store.checkpoint().unwrap(), Some(gateway(5, true)));
    assert_eq!(store.cursor("14").unwrap().as_deref(), Some("101"));
    assert_eq!(store.records(10).unwrap(), [item]);
    store.finish_history("session").unwrap();
    store.acknowledge("101").unwrap();
    drop(store);
    let reopened = Store::open(&db).unwrap();
    assert_eq!(reopened.checkpoint().unwrap(), Some(gateway(5, false)));
    assert_eq!(reopened.records(10).unwrap(), []);
}

#[test]
fn replay_does_not_release_live_messages_ahead_of_archived_history() {
    let directory = tempdir().unwrap();
    let db = directory.path().join("state.sqlite");
    let mut store = Store::open(&db).unwrap();
    let point = gateway(6, true);
    store
        .buffer_message("14", "204", Some(&record("204")), &point)
        .unwrap();
    assert_eq!(store.records(200).unwrap(), []);
    drop(store);
    let mut store = Store::open(&db).unwrap();
    assert_eq!(store.checkpoint().unwrap(), Some(point));
    for id in 100..=204 {
        let id = id.to_string();
        store
            .commit_dispatch(DispatchCommit {
                checkpoint: None,
                record: Some(&record(&id)),
                cursor: Some(("14", &id)),
            })
            .unwrap();
    }
    store.finish_history("session").unwrap();
    let expected: Vec<_> = (100..=204).map(|id| record(&id.to_string())).collect();
    assert_eq!(store.records(200).unwrap(), expected);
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
    assert_eq!(store.records(10).unwrap(), [record("interaction-102")]);
    assert!(!store.release_callback("102").unwrap());
}

#[test]
fn send_marker_nonce_and_first_body_survive_a_restart() {
    let directory = tempdir().unwrap();
    let db = directory.path().join("state.sqlite");
    let mut store = Store::open(&db).unwrap();
    let initial = store
        .reserve_send("origin", "14", "known-nonce", 101)
        .unwrap();
    store
        .stage_send(initial.marker, &json!({"test": "first"}), None)
        .unwrap();
    drop(store);
    let mut store = Store::open(&db).unwrap();
    let saved = store
        .reserve_send("origin", "14", "fresh-nonce", 222)
        .unwrap();
    assert_eq!(saved.marker, initial.marker);
    assert_eq!(saved.nonce, "known-nonce");
    assert_eq!(saved.created_ms, 101);
    store
        .stage_send(saved.marker, &json!({"test": "second"}), None)
        .unwrap();
    let pending = store.pending_sends().unwrap();
    assert_eq!(pending, [saved]);
    store.finish_send(initial.marker, "202", None).unwrap();
    assert_eq!(store.pending_sends().unwrap(), []);
}
