// SPDX-FileCopyrightText: 2026 Fabio Rovai
// SPDX-License-Identifier: MIT
// Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)

use std::sync::Arc;

use open_ontologies::graph::GraphStore;
use open_ontologies::mcp_results::{McpRuntimeOptions, sha256_hex};
use open_ontologies::server::OpenOntologiesServer;
use open_ontologies::state::StateDb;
use open_ontologies::toolfilter::ToolFilter;
use rmcp::ServiceExt;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const ONTOLOGY: &str = r#"@prefix ex: <https://example.org/scoped-test#> .
@prefix owl: <http://www.w3.org/2002/07/owl#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
ex:Cat a owl:Class ; owl:disjointWith ex:Dog .
ex:Dog a owl:Class .
ex:CatDog a owl:Class ; rdfs:subClassOf ex:Cat, ex:Dog ."#;

const SHAPES: &str = r#"@prefix ex: <https://example.org/scoped-test#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
ex:Shape a sh:NodeShape ; sh:targetNode ex:CatDog ;
  sh:property [ sh:path <http://www.w3.org/2000/01/rdf-schema#label> ; sh:minCount 1 ] ."#;

async fn run_mcp_calls(
    server: OpenOntologiesServer,
    calls: Vec<(&str, Value)>,
) -> Vec<(bool, Value)> {
    let (mut client, pipe) = tokio::io::duplex(512 * 1024);
    let mut lines = vec![
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "inline-scoped-test", "version": "1"}
            }
        })
        .to_string(),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
    ];
    for (idx, (name, args)) in calls.iter().enumerate() {
        lines.push(
            json!({
                "jsonrpc": "2.0",
                "id": idx + 2,
                "method": "tools/call",
                "params": {"name": name, "arguments": args}
            })
            .to_string(),
        );
    }
    for line in &lines {
        client.write_all(line.as_bytes()).await.unwrap();
        client.write_all(b"\n").await.unwrap();
    }
    client.flush().await.unwrap();

    let service = server
        .serve(open_ontologies::mcp_handshake::guard(pipe))
        .await
        .unwrap();
    let mut reader = BufReader::new(client).lines();
    let mut out = Vec::new();
    let want = calls.len() + 1;
    let mut replies = Vec::new();
    while replies.len() < want {
        let line = tokio::time::timeout(std::time::Duration::from_secs(30), reader.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        replies.push(serde_json::from_str::<Value>(&line).unwrap());
    }
    drop(reader);
    service.cancel().await.unwrap();

    for reply in replies.into_iter().skip(1) {
        let res = &reply["result"];
        let is_err = res["isError"].as_bool().unwrap_or(false);
        let text = res["content"][0]["text"].as_str().unwrap_or("");
        let body: Value =
            serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_string()));
        out.push((is_err, body));
    }
    out
}

fn make_server(tmp: &tempfile::TempDir) -> (OpenOntologiesServer, Arc<GraphStore>) {
    let db = StateDb::open(&tmp.path().join("state.db")).unwrap();
    let graph = Arc::new(GraphStore::new());
    let cache = open_ontologies::config::CacheConfig {
        dir: tmp.path().join("cache").to_string_lossy().into_owned(),
        ..Default::default()
    };
    let server = OpenOntologiesServer::new_with_repo_options(
        db,
        graph.clone(),
        None,
        Default::default(),
        cache,
        ToolFilter::default(),
        vec![],
    )
    .with_mcp_runtime_options(McpRuntimeOptions {
        data_roots: vec![tmp.path().to_path_buf()],
        ..Default::default()
    });
    (server, graph)
}

#[tokio::test]
async fn inline_convert_all_seven_formats_file_iri_and_ofn_diagnostics() {
    let tmp = tempfile::tempdir().unwrap();
    let (server, graph) = make_server(&tmp);
    let ttl = "@prefix ex: <https://example.org/> . @prefix owl: <http://www.w3.org/2002/07/owl#> . ex:Cell a owl:Class .";

    let mut calls = vec![];
    for target in ["turtle", "ntriples", "rdfxml", "nquads", "trig", "jsonld", "ofn"] {
        calls.push((
            "onto_convert",
            json!({"inline_content": ttl, "from": "turtle", "to": target}),
        ));
    }
    calls.push((
        "onto_convert",
        json!({
            "inline_content": "<urn:s> <urn:p> \"val\" <urn:g> .\n<urn:s> <urn:p> \"def\" .",
            "from": "nquads",
            "to": "trig"
        }),
    ));
    calls.push((
        "onto_convert",
        json!({
            "inline_content": "<urn:s> <urn:p> _:b . _:b <http://www.w3.org/1999/02/22-rdf-syntax-ns#first> <urn:o> .",
            "from": "turtle",
            "to": "ofn"
        }),
    ));
    // Relative & file IRIs rejected
    calls.push((
        "onto_convert",
        json!({"inline_content": "<#Cell> <urn:p> \"v\" .", "from": "turtle", "to": "ntriples"}),
    ));
    calls.push((
        "onto_convert",
        json!({"inline_content": "<file:///tmp/a> <urn:p> \"v\" .", "from": "ntriples", "to": "ntriples"}),
    ));
    // Explicit @base accepted
    calls.push((
        "onto_convert",
        json!({"inline_content": "@base <https://e/doc> . <#Cell> <urn:p> \"v\" .", "from": "turtle", "to": "ntriples"}),
    ));
    // Output & ambiguous path rejected
    calls.push((
        "onto_convert",
        json!({"inline_content": ttl, "from": "turtle", "to": "turtle", "output": "/tmp/nope.ttl"}),
    ));
    calls.push((
        "onto_convert",
        json!({"inline_content": ttl, "path": "/tmp/a.ttl", "from": "turtle", "to": "turtle"}),
    ));

    let results = run_mcp_calls(server, calls).await;
    for (idx, target) in ["turtle", "ntriples", "rdfxml", "nquads", "trig", "jsonld", "ofn"]
        .iter()
        .enumerate()
    {
        let (is_err, body) = &results[idx];
        assert!(!is_err, "{target}: {body}");
        assert_eq!(body["execution_scope"], "request");
        assert_eq!(body["persistent_store_modified"], false);
        assert!(!body["content"].as_str().unwrap_or("").is_empty());
        if *target == "ofn" {
            assert!(body.get("constructs_not_exported").is_some());
            assert!(body.get("constructs_not_round_trippable").is_some());
        }
    }
    // Named graph preserved in trig
    assert!(!results[7].0);
    assert!(results[7].1["content"].as_str().unwrap().contains("urn:g"));
    // OFN unexported diagnostics retained
    assert!(!results[8].0);
    assert_eq!(results[8].1["exports_fewer_triples_than_read"], true);
    // Relative & file IRIs rejected with file IRIs message
    for idx in [9, 10] {
        assert!(results[idx].0, "idx {idx}: {:?}", results[idx]);
        assert!(results[idx].1["error"].as_str().unwrap().contains("file IRIs"));
        assert_eq!(results[idx].1["error_code"], "inline_file_iri");
    }
    // Explicit base accepted
    assert!(!results[11].0);
    assert!(results[11].1["content"].as_str().unwrap().contains("https://e/doc#Cell"));
    // Output & ambiguous path rejected
    assert!(results[12].0 && results[12].1["error_code"] == "invalid_arguments");
    assert!(results[13].0 && results[13].1["error_code"] == "invalid_arguments");
    assert_eq!(graph.triple_count(), 0);
}

#[tokio::test]
async fn load_mutual_exclusion_inline_ingest_diff_and_scoped_tools() {
    let tmp = tempfile::tempdir().unwrap();
    let allowed_shapes = tmp.path().join("shapes.ttl");
    std::fs::write(&allowed_shapes, SHAPES).unwrap();
    let file_a = tmp.path().join("a.ttl");
    std::fs::write(&file_a, "<https://example.org/A> a <https://example.org/Class> .\n").unwrap();
    let (server, graph) = make_server(&tmp);

    let json_data = r#"[{"id":1,"name":"Ada"}]"#;
    let ns = "https://example.org/ingest-test/";
    let expected_src = format!("{ns}source/inline-{}", sha256_hex(json_data.as_bytes()));

    let calls = vec![
        // onto_load mutual exclusion
        (
            "onto_load",
            json!({"path": file_a.to_str().unwrap(), "turtle": "<urn:x> a <urn:C> ."}),
        ),
        // onto_ingest inline dry_run
        (
            "onto_ingest",
            json!({"inline_data": "id,name\n1,Ada\n", "format": "csv", "dry_run": true}),
        ),
        // onto_ingest unsupported inline format
        (
            "onto_ingest",
            json!({"inline_data": "bin", "format": "xlsx"}),
        ),
        // onto_diff inline & blank nodes & mixed
        (
            "onto_diff",
            json!({"old_content": "[] a <urn:C> .", "new_content": "[] a <urn:C> ."}),
        ),
        (
            "onto_diff",
            json!({"old_path": file_a.to_str().unwrap(), "new_content": "<https://example.org/A> a <https://example.org/Class> ; <https://example.org/p> 1 ."}),
        ),
        // 8 scoped tools with ontology_turtle
        (
            "onto_reason",
            json!({"ontology_turtle": ONTOLOGY, "profile": "rdfs", "materialize": true}),
        ),
        ("onto_defects", json!({"ontology_turtle": ONTOLOGY})),
        ("onto_classify_el", json!({"ontology_turtle": ONTOLOGY})),
        (
            "onto_dl_check",
            json!({"ontology_turtle": ONTOLOGY, "sub_class": "https://example.org/scoped-test#CatDog", "super_class": "<https://example.org/scoped-test#Cat>"}),
        ),
        (
            "onto_dl_explain",
            json!({"ontology_turtle": ONTOLOGY, "class_iri": "https://example.org/scoped-test#CatDog"}),
        ),
        (
            "onto_justify",
            json!({"ontology_turtle": ONTOLOGY, "triple": "<https://example.org/scoped-test#CatDog> <http://www.w3.org/2000/01/rdf-schema#subClassOf> <https://example.org/scoped-test#Cat>"}),
        ),
        (
            "onto_shacl",
            json!({"ontology_turtle": ONTOLOGY, "shapes": allowed_shapes.to_str().unwrap(), "inline": false}),
        ),
        (
            "onto_communities",
            json!({"ontology_turtle": "<urn:a> <urn:e> <urn:b> .", "min_size": 1}),
        ),
        // Reject certificate_dir in scoped mode
        (
            "onto_reason",
            json!({"ontology_turtle": ONTOLOGY, "certificate_dir": "/tmp/not-created"}),
        ),
        // Live inline ingest with deterministic sha256 provenance
        (
            "onto_ingest",
            json!({"inline_data": json_data, "format": "json", "base_iri": ns, "provenance": true}),
        ),
        (
            "onto_query",
            json!({"query": format!("SELECT ?label WHERE {{ <{expected_src}> <http://www.w3.org/2000/01/rdf-schema#label> ?label }}")}),
        ),
    ];

    let results = run_mcp_calls(server, calls).await;
    assert!(results[0].0 && results[0].1["error_code"] == "invalid_arguments");
    assert!(!results[1].0 && results[1].1["triples_loaded"] == 0 && results[1].1["triples_generated"].as_u64().unwrap() > 0);
    assert!(results[2].0);
    assert!(!results[3].0 && results[3].1["added"] == 0 && results[3].1["removed"] == 0);
    assert!(!results[4].0 && results[4].1["added"] == 1 && results[4].1["removed"] == 0);
    for idx in 5..=12 {
        assert!(!results[idx].0, "scoped idx {idx}: {:?}", results[idx]);
        assert_eq!(results[idx].1["execution_scope"], "request", "idx {idx}");
        assert_eq!(results[idx].1["persistent_store_modified"], false, "idx {idx}");
    }
    assert_eq!(results[9].1["satisfiable"], false);
    assert_eq!(results[11].1["conforms"], false);
    assert!(results[13].0 && results[13].1["error_code"] == "invalid_arguments");
    assert!(!results[14].0 && results[14].1["triples_loaded"].as_u64().unwrap() > 0 && results[14].1["provenance_triples"].as_u64().unwrap() > 0);
    assert!(!results[15].0 && !results[15].1["results"].as_array().unwrap().is_empty());
    assert!(graph.triple_count() > 0);
}
