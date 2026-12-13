// SPDX-FileCopyrightText: 2026 Fabio Rovai
// SPDX-License-Identifier: MIT
// Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)

use std::collections::BTreeMap;
use std::sync::Arc;

use open_ontologies::contracts::{
    ContractCompareInput, ContractGetInput, ContractPublishInput, ContractRef,
    ContractSaveDraftInput, ContractSearchInput,
};
use open_ontologies::graph::GraphStore;
use open_ontologies::mcp_results::McpRuntimeOptions;
use open_ontologies::server::OpenOntologiesServer;
use open_ontologies::state::StateDb;
use rmcp::handler::server::wrapper::Parameters;
use serde_json::Value;

fn test_server(origin: Option<&str>) -> (tempfile::TempDir, OpenOntologiesServer) {
    let tmp = tempfile::tempdir().unwrap();
    let db = StateDb::open(&tmp.path().join("state.db")).unwrap();
    let graph = Arc::new(GraphStore::new());
    let mut opts = McpRuntimeOptions::default();
    opts.contracts_origin = origin.map(str::to_string);
    let server = OpenOntologiesServer::new_with_graph(db, graph).with_mcp_runtime_options(opts);
    (tmp, server)
}

#[tokio::test]
async fn contracts_disabled_by_default_and_opt_in_merges_five_tools() {
    let (_t1, off) = test_server(None);
    let off_tools = off.list_tool_definitions();
    assert!(
        !off_tools.iter().any(|t| t.name.starts_with("onto_contract_")),
        "contract tools must not be advertised without contracts_origin"
    );
    let disabled: Value = serde_json::from_str(
        &off.onto_contract_search(Parameters(ContractSearchInput::default()))
            .await,
    )
    .unwrap();
    assert_eq!(disabled["error_code"], "feature_unavailable");

    let (_t2, on) = test_server(Some("https://contracts.example"));
    let on_tools = on.list_tool_definitions();
    assert_eq!(on_tools.len(), off_tools.len() + 5);
    let cmp_tool = on_tools
        .iter()
        .find(|t| t.name == "onto_contract_compare")
        .expect("onto_contract_compare tool");
    let cmp_schema = serde_json::to_value(&cmp_tool.input_schema).unwrap();
    assert!(
        cmp_schema.get("$defs").is_none(),
        "onto_contract_compare must inline ContractRef without $defs/$ref siblings: {cmp_schema:#}"
    );
    let status: Value = serde_json::from_str(&on.status_json()).unwrap();
    assert_eq!(status["tools"].as_u64().unwrap() as usize, on_tools.len());
    assert_eq!(
        status["tool_surface"]["exposed"].as_u64().unwrap() as usize,
        on_tools.len()
    );
}

#[tokio::test]
async fn contract_draft_publish_search_get_compare_lifecycle() {
    let (_tmp, server) = test_server(Some("https://contracts.example"));

    let ont_v1 = r#"
        @prefix ex: <https://contracts.example/vocab/orders#> .
        @prefix owl: <http://www.w3.org/2002/07/owl#> .
        @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
        ex:Order a owl:Class ; rdfs:label "Order"@en .
        ex:orderId a owl:DatatypeProperty ; rdfs:label "order id"@en .
    "#;
    let shapes_v1 = r#"
        @prefix ex: <https://contracts.example/vocab/orders#> .
        @prefix sh: <http://www.w3.org/ns/shacl#> .
        ex:OrderShape a sh:NodeShape ;
            sh:targetClass ex:Order ;
            sh:property [ sh:path ex:orderId ; sh:minCount 1 ] .
    "#;
    let sample_ok = r#"
        @prefix ex: <https://contracts.example/vocab/orders#> .
        ex:o1 a ex:Order ; ex:orderId "ORD-1" .
    "#;

    let mut examples = BTreeMap::new();
    examples.insert("valid-order".to_string(), sample_ok.to_string());

    // 1. Save initial draft (omitting description to verify empty co:description is emitted).
    let save_in = ContractSaveDraftInput {
        contract: "orders".to_string(),
        request_id: "req-draft-1".to_string(),
        expected_revision: None,
        title: "Orders Contract".to_string(),
        description: None,
        source_iri: None,
        ontology_turtle: ont_v1.to_string(),
        shapes_turtle: Some(shapes_v1.to_string()),
        examples: Some(examples),
    };
    let res1: Value =
        serde_json::from_str(&server.onto_contract_save_draft(Parameters(save_in.clone())).await)
            .unwrap();
    assert_eq!(res1["ok"], true, "{res1:#}");
    assert_eq!(res1["replayed"], false);
    assert_eq!(res1["persistent_store_modified"], true);
    let rev1 = res1["receipt"]["revision"].as_str().unwrap().to_string();
    assert_eq!(rev1.len(), 32);

    // 2. Idempotent replay with same request_id & same input.
    let replay: Value =
        serde_json::from_str(&server.onto_contract_save_draft(Parameters(save_in.clone())).await)
            .unwrap();
    assert_eq!(replay["ok"], true, "{replay:#}");
    assert_eq!(replay["replayed"], true);
    assert_eq!(replay["persistent_store_modified"], false);
    assert_eq!(replay["receipt"]["revision"], rev1);

    // 3. Conflicting input with same request_id.
    let mut conflict_in = save_in.clone();
    conflict_in.title = "Different Title".to_string();
    let conflict: Value = serde_json::from_str(
        &server.onto_contract_save_draft(Parameters(conflict_in)).await,
    )
    .unwrap();
    assert_eq!(conflict["error_code"], "request_id_conflict", "{conflict:#}");

    // 4. Publish draft to release 1.0.
    let pub_res: Value = serde_json::from_str(
        &server
            .onto_contract_publish(Parameters(ContractPublishInput {
                contract: "orders".to_string(),
                version: "1.0".to_string(),
                expected_revision: rev1.clone(),
                request_id: "req-pub-1".to_string(),
            }))
            .await,
    )
    .unwrap();
    assert_eq!(pub_res["ok"], true, "{pub_res:#}");
    assert_eq!(pub_res["receipt"]["edition"], "1.0");
    assert_eq!(pub_res["receipt"]["status"], "released");

    // 5. Duplicate release version rejected with version_exists.
    let dup_pub: Value = serde_json::from_str(
        &server
            .onto_contract_publish(Parameters(ContractPublishInput {
                contract: "orders".to_string(),
                version: "1.0".to_string(),
                expected_revision: rev1.clone(),
                request_id: "req-pub-2".to_string(),
            }))
            .await,
    )
    .unwrap();
    assert_eq!(dup_pub["error_code"], "version_exists", "{dup_pub:#}");

    // 6. Search contracts and terms.
    let search: Value = serde_json::from_str(
        &server
            .onto_contract_search(Parameters(ContractSearchInput {
                query: Some("Order".to_string()),
                kind: Some("all".to_string()),
                status: None,
                offset: Some(0),
            }))
            .await,
    )
    .unwrap();
    assert!(
        search["contracts"].as_array().unwrap().len() >= 2,
        "{search:#}"
    );
    assert!(!search["terms"].as_array().unwrap().is_empty(), "{search:#}");

    // 7. Get ontology part and receipt lookup.
    let got: Value = serde_json::from_str(
        &server
            .onto_contract_get(Parameters(ContractGetInput {
                contract: Some("orders".to_string()),
                edition: Some("1.0".to_string()),
                part: Some("ontology".to_string()),
                ..Default::default()
            }))
            .await,
    )
    .unwrap();
    assert_eq!(got["part"], "ontology", "{got:#}");
    assert!(got["turtle"].as_str().unwrap().contains("Order"));

    let rcpt: Value = serde_json::from_str(
        &server
            .onto_contract_get(Parameters(ContractGetInput {
                contract: Some("orders".to_string()),
                edition: Some("draft".to_string()),
                request_id: Some("req-draft-1".to_string()),
                ..Default::default()
            }))
            .await,
    )
    .unwrap();
    assert_eq!(rcpt["revision"], rev1, "{rcpt:#}");

    // 8. Update draft with stricter SHACL (minCount 2 on orderId) and compare 1.0 vs draft.
    let shapes_v2 = r#"
        @prefix ex: <https://contracts.example/vocab/orders#> .
        @prefix sh: <http://www.w3.org/ns/shacl#> .
        ex:OrderShape a sh:NodeShape ;
            sh:targetClass ex:Order ;
            sh:property [ sh:path ex:orderId ; sh:minCount 2 ] .
    "#;
    let upd: Value = serde_json::from_str(
        &server
            .onto_contract_save_draft(Parameters(ContractSaveDraftInput {
                contract: "orders".to_string(),
                request_id: "req-draft-2".to_string(),
                expected_revision: Some(rev1),
                title: "Orders Contract v2".to_string(),
                description: Some("Stricter orderId cardinality".to_string()),
                source_iri: None,
                ontology_turtle: ont_v1.to_string(),
                shapes_turtle: Some(shapes_v2.to_string()),
                examples: None,
            }))
            .await,
    )
    .unwrap();
    assert_eq!(upd["ok"], true, "{upd:#}");

    let cmp: Value = serde_json::from_str(
        &server
            .onto_contract_compare(Parameters(ContractCompareInput {
                old: ContractRef {
                    contract: "orders".to_string(),
                    edition: Some("1.0".to_string()),
                    revision: None,
                },
                new: ContractRef {
                    contract: "orders".to_string(),
                    edition: Some("draft".to_string()),
                    revision: None,
                },
                examples: None,
            }))
            .await,
    )
    .unwrap();
    assert_eq!(cmp["persistent_store_modified"], false, "{cmp:#}");
    assert_eq!(
        cmp["old_accepts_new_rejects"],
        serde_json::json!(["old/valid-order"]),
        "{cmp:#}"
    );
}
