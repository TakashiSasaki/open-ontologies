// SPDX-FileCopyrightText: 2026 Fabio Rovai
// SPDX-License-Identifier: MIT
// Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)

use std::sync::Arc;

use open_ontologies::graph::GraphStore;
use open_ontologies::inputs::{OntoDefectsInput, OntoClassifyElInput};
use open_ontologies::plan_validate::{PlanStep, validate_plan};
use open_ontologies::server::OpenOntologiesServer;
use open_ontologies::shacl::ShaclValidator;
use open_ontologies::state::StateDb;
use rmcp::handler::server::wrapper::Parameters;
use serde_json::Value;

fn test_server() -> (tempfile::TempDir, OpenOntologiesServer) {
    let tmp = tempfile::tempdir().unwrap();
    let db = StateDb::open(&tmp.path().join("state.db")).unwrap();
    let graph = Arc::new(GraphStore::new());
    let server = OpenOntologiesServer::new_with_graph(db, graph);
    (tmp, server)
}

#[tokio::test]
async fn defects_and_classify_el_enforce_scope_and_max_seconds() {
    let (_tmp, server) = test_server();

    // 1. max_seconds out of range fails closed.
    let bad: Value = serde_json::from_str(
        &server
            .onto_defects(Parameters(OntoDefectsInput {
                max_seconds: Some(21),
                ..Default::default()
            }))
            .await,
    )
    .unwrap();
    assert_eq!(bad["code"], "invalid_arguments", "{bad:#}");
    assert_eq!(bad["complete"], false);
    assert_eq!(bad["analysis_complete"], false);

    // 2. Mutually exclusive ontology_turtle + graph_iri fails closed.
    let both: Value = serde_json::from_str(
        &server
            .onto_defects(Parameters(OntoDefectsInput {
                ontology_turtle: Some("@prefix ex: <http://example.org/> . ex:A a <http://www.w3.org/2002/07/owl#Class> .".into()),
                graph_iri: Some("http://example.org/g1".into()),
                ..Default::default()
            }))
            .await,
    )
    .unwrap();
    assert_eq!(both["code"], "invalid_arguments", "{both:#}");
    assert_eq!(both["complete"], false);

    // 3. Inline ontology_turtle succeeds with request scope metadata.
    let inline: Value = serde_json::from_str(
        &server
            .onto_defects(Parameters(OntoDefectsInput {
                ontology_turtle: Some(
                    "@prefix ex: <http://example.org/> .\n@prefix owl: <http://www.w3.org/2002/07/owl#> .\nex:A a owl:Class .\n".into(),
                ),
                max_seconds: Some(5),
                ..Default::default()
            }))
            .await,
    )
    .unwrap();
    assert_eq!(inline["execution_scope"], "request", "{inline:#}");
    assert_eq!(inline["persistent_store_modified"], false);
    assert_eq!(inline["complete"], true);
    assert_eq!(inline["analysis_complete"], true);
    assert_eq!(inline["analysis_scope"]["kind"], "inline_ontology_turtle");
    assert_eq!(inline["max_seconds"], 5);

    // 4. Schema advertises maximum = 20 on max_seconds.
    let schema = schemars::schema_for!(OntoDefectsInput);
    let schema_json = serde_json::to_value(&schema).unwrap();
    assert_eq!(
        schema_json["properties"]["max_seconds"]["maximum"], 20,
        "{schema_json:#}"
    );
    let el_schema = schemars::schema_for!(OntoClassifyElInput);
    let el_schema_json = serde_json::to_value(&el_schema).unwrap();
    assert_eq!(
        el_schema_json["properties"]["max_seconds"]["maximum"], 20,
        "{el_schema_json:#}"
    );
}

#[test]
fn shacl_check_covers_property_shapes_complex_paths_and_custom_targets() {
    let graph = Arc::new(GraphStore::new());
    graph
        .load_turtle(
            r#"
            @prefix ex: <http://example.org/> .
            @prefix owl: <http://www.w3.org/2002/07/owl#> .
            ex:Person a owl:Class .
            ex:knows a owl:ObjectProperty .
            "#,
            None,
        )
        .unwrap();

    let shapes = r#"
        @prefix ex: <http://example.org/> .
        @prefix sh: <http://www.w3.org/ns/shacl#> .
        ex:PropOnlyShape a sh:PropertyShape ;
            sh:targetSubjectsOf ex:missingTargetProp ;
            sh:path [ sh:inversePath ex:missingInverseProp ] .
        ex:CustomTargetShape a sh:NodeShape ;
            sh:target ex:SomeCustomTarget .
    "#;

    let report: Value =
        serde_json::from_str(&ShaclValidator::check_shapes(&graph, shapes).unwrap()).unwrap();
    assert_eq!(report["parses"], true, "{report:#}");
    assert_eq!(report["ok"], false, "{report:#}");
    assert_eq!(report["reference_check_complete"], false, "{report:#}");
    let kinds: Vec<&str> = report["issues"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["kind"].as_str())
        .collect();
    assert!(kinds.contains(&"missing_target_property"), "{report:#}");
    assert!(kinds.contains(&"missing_path"), "{report:#}");
    assert!(kinds.contains(&"incomplete_reference_check"), "{report:#}");
}

#[test]
fn plan_validate_enforces_caps_and_goal_term_validation() {
    let tmp = tempfile::tempdir().unwrap();
    let db = StateDb::open(&tmp.path().join("state.db")).unwrap();
    let graph = Arc::new(GraphStore::new());

    // Reject > 256 steps.
    let too_many: Vec<PlanStep> = (0..257)
        .map(|i| PlanStep {
            action_name: format!("a{i}"),
            bindings: Default::default(),
        })
        .collect();
    let err = validate_plan(&db, &graph, &too_many, &[]).unwrap_err();
    assert!(err.to_string().contains("256"), "{err}");

    // Reject SPARQL injection / blank node in goal_facts.
    let inj = vec![(
        "<http://example.org/s>".to_string(),
        "<http://example.org/p>".to_string(),
        "?x } UNION { ?a ?b ?c".to_string(),
    )];
    assert!(validate_plan(&db, &graph, &[], &inj).is_err());

    let bnode = vec![(
        "_:b0".to_string(),
        "<http://example.org/p>".to_string(),
        "<http://example.org/o>".to_string(),
    )];
    assert!(validate_plan(&db, &graph, &[], &bnode).is_err());

    // Valid empty plan with valid literal goal succeeds and reports persistent_store_modified=false.
    let ok = validate_plan(
        &db,
        &graph,
        &[],
        &[(
            "<http://example.org/s>".to_string(),
            "<http://example.org/p>".to_string(),
            "\"hello\"@en".to_string(),
        )],
    )
    .unwrap();
    assert!(ok.valid);
    assert!(!ok.persistent_store_modified);
    assert_eq!(ok.unsatisfied_goals.len(), 1);
}
