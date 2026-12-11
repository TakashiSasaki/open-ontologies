// SPDX-FileCopyrightText: 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
// SPDX-License-Identifier: MIT
// Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)

use open_ontologies::{
    config::CacheConfig,
    graph::GraphStore,
    policy::{self, PolicyRule},
    registry::OntologyRegistry,
    state::StateDb,
};
use std::{sync::Arc, time::Duration};

fn assert_foreign_key_failure(error: &rusqlite::Error) {
    assert!(
        matches!(error, rusqlite::Error::SqliteFailure(code, _)
            if code.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY),
        "expected a real SQLite deferred foreign-key COMMIT failure, got {error:?}"
    );
}

#[test]
fn commit_failed_unload_preserves_cache_index_active_slot_and_complete_dataset() {
    check_commit_failed_unload(false);
}

#[test]
fn commit_failed_unload_restoration_survives_reopening_persistent_store() {
    check_commit_failed_unload(true);
}

fn check_commit_failed_unload(persistent: bool) {
    let dir = tempfile::tempdir().unwrap();
    let db = StateDb::open(&dir.path().join("state.db")).unwrap();
    let rdf_path = dir.path().join("rdf");
    let graph = Arc::new(if persistent {
        GraphStore::open_persistent(&rdf_path).unwrap()
    } else {
        GraphStore::new()
    });
    graph.bind_policy_db(db.clone());
    let source = dir.path().join("commit-failure.nq");
    std::fs::write(
        &source,
        "<urn:default> <urn:p> <urn:o> .\n\
         <urn:named> <urn:p> \"01\"^^<http://www.w3.org/2001/XMLSchema#integer> <urn:graph> .\n",
    )
    .unwrap();
    let registry = Arc::new(
        OntologyRegistry::new(
            graph.clone(),
            db.clone(),
            CacheConfig {
                dir: dir.path().join("cache").to_string_lossy().into_owned(),
                idle_ttl_secs: 0,
                ..Default::default()
            },
        )
        .unwrap(),
    );
    let loaded = registry
        .load_file(source.to_str().unwrap(), Default::default())
        .unwrap();
    // Recovery must preserve live mutations too, not reload the compile cache
    // or flatten named graphs. N-Quads alone cannot describe an empty graph.
    graph
        .load_nquads("_:live <urn:p> <urn:derived> _:live_graph .")
        .unwrap();
    graph.sparql_update("CREATE GRAPH <urn:empty>").unwrap();
    policy::register_rule(
        &db,
        &PolicyRule {
            name: "allow_unload".into(),
            effect: "deny".into(),
            condition: "ASK { FILTER(false) }".into(),
            description: None,
        },
    )
    .unwrap();

    {
        let mut conn = db.conn();
        assert_eq!(
            conn.query_row("PRAGMA foreign_keys", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            1
        );
        conn.execute_batch(
            "CREATE TABLE cache_reference (
                name TEXT REFERENCES ontology_cache(name) DEFERRABLE INITIALLY DEFERRED
             )",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO cache_reference(name) VALUES (?1)",
            [&loaded.name],
        )
        .unwrap();
        // Prove the injection point: DELETE succeeds, only COMMIT fails. This
        // uses SQLite's public constraint mechanism, not an error-return mock.
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap();
        assert_eq!(
            tx.execute("DELETE FROM ontology_cache WHERE name = ?1", [&loaded.name])
                .unwrap(),
            1
        );
        let error = tx.commit().unwrap_err();
        assert_foreign_key_failure(&error);
        eprintln!("deferred-FK probe: DELETE succeeded; COMMIT failed: {error}");
        assert!(conn.is_autocommit(), "failed probe must roll back on drop");
    }

    let rows_before = registry.list_cached().unwrap();
    let mut active_before = registry.status()["active"].clone();
    active_before.as_object_mut().unwrap().remove("idle_seconds");
    let cache_before = std::fs::read(&loaded.cache_path).unwrap();
    let mut quads_before = graph.all_quads().unwrap();
    quads_before.sort();
    let names_query = "SELECT ?g WHERE { GRAPH ?g {} } ORDER BY ?g";
    let names_before = graph.sparql_select(names_query).unwrap();
    assert!(names_before.contains("urn:empty"));

    let (tx, rx) = std::sync::mpsc::channel();
    let worker = {
        let registry = registry.clone();
        std::thread::spawn(move || tx.send(registry.unload(true)).unwrap())
    };
    let error = rx
        .recv_timeout(Duration::from_secs(3))
        .expect("COMMIT failure recovery must not re-enter the metadata mutex")
        .unwrap_err();
    worker.join().unwrap();
    assert_foreign_key_failure(error.downcast_ref::<rusqlite::Error>().unwrap());
    eprintln!("unload propagated SQLite COMMIT failure: {error:#}");

    let rows_after = registry.list_cached().unwrap();
    let mut active_after = registry.status()["active"].clone();
    active_after.as_object_mut().unwrap().remove("idle_seconds");
    let mut quads_after = graph.all_quads().unwrap();
    quads_after.sort();
    assert_eq!(
        (
            rows_after,
            active_after,
            std::fs::read(&loaded.cache_path).ok(),
            quads_after,
            graph.sparql_select(names_query).unwrap(),
        ),
        (
            rows_before,
            active_before,
            Some(cache_before),
            quads_before.clone(),
            names_before.clone(),
        ),
        "a synchronous SQLite COMMIT failure must preserve cache bytes, index, active slot, and the complete live RDF dataset"
    );
    assert!(db.conn().is_autocommit(), "failed unload must roll back SQL");
    assert_eq!(
        std::fs::read_dir(registry.cache().cache_dir()).unwrap().count(),
        1,
        "successful restoration must not leak a recovery link"
    );
    if persistent {
        drop(registry);
        drop(graph);
        let reopened = GraphStore::open_persistent(&rdf_path).unwrap();
        let mut quads = reopened.all_quads().unwrap();
        quads.sort();
        assert_eq!(quads, quads_before);
        assert_eq!(reopened.sparql_select(names_query).unwrap(), names_before);
        return;
    }

    // Clearing the real constraint allows the same unload to succeed without
    // leaked locks, stale recovery state, or a missing cache file.
    db.conn()
        .execute("DELETE FROM cache_reference", [])
        .unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = {
        let registry = registry.clone();
        std::thread::spawn(move || tx.send(registry.unload(true)).unwrap())
    };
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(3))
            .expect("authorized retry after COMMIT failure must not deadlock")
            .unwrap(),
        Some(loaded.name)
    );
    worker.join().unwrap();
    assert_eq!(graph.triple_count(), 0);
    let names_after: serde_json::Value =
        serde_json::from_str(&graph.sparql_select(names_query).unwrap()).unwrap();
    assert_eq!(names_after["results"], serde_json::json!([]));
    assert!(registry.status()["active"].is_null());
    assert!(registry.list_cached().unwrap().is_empty());
    assert!(!std::path::Path::new(&loaded.cache_path).exists());
    assert_eq!(std::fs::read_dir(registry.cache().cache_dir()).unwrap().count(), 0);
}
