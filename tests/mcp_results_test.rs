// SPDX-FileCopyrightText: 2026 Fabio Rovai
// SPDX-License-Identifier: MIT
// Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)

use std::sync::Arc;

use open_ontologies::config::{
    McpConfig, resolve_capability_file, resolve_contracts_origin, resolve_data_roots,
    resolve_max_private_workers, resolve_private_timeout_secs,
};
use open_ontologies::graph::GraphStore;
use open_ontologies::mcp_results::{
    McpRuntimeOptions, POLICY_DETAIL_THRESHOLD, decorate_tool_result, is_valid_call_ref,
    sha256_hex, valid_contract_origin,
};
use open_ontologies::server::OpenOntologiesServer;
use open_ontologies::state::StateDb;
use open_ontologies::toolfilter::ToolFilter;
use rmcp::ServiceExt;
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

fn make_result(text: String, structured: Option<Value>) -> CallToolResult {
    let mut res: CallToolResult = serde_json::from_value(json!({
        "content": [{"type": "text", "text": text}],
    }))
    .unwrap();
    res.structured_content = structured;
    res
}

#[test]
fn contract_origin_and_call_ref_validation() {
    assert!(valid_contract_origin(""));
    assert!(valid_contract_origin("https://contracts.example.test"));
    assert!(valid_contract_origin("https://contracts.example.test:8443"));
    assert!(valid_contract_origin("https://[::1]:8443"));
    assert!(!valid_contract_origin("http://contracts.example.test"));
    assert!(!valid_contract_origin("https://user@contracts.example.test"));
    assert!(!valid_contract_origin("https://contracts.example.test/path"));
    assert!(!valid_contract_origin("https://contracts.example.test?a=1"));
    assert!(!valid_contract_origin("https://contracts.example.test#frag"));
    assert!(!valid_contract_origin("https://:8443"));

    assert!(is_valid_call_ref("0123456789abcdef0123456789abcdef"));
    assert!(!is_valid_call_ref("0123456789ABCDEF0123456789abcdef"));
    assert!(!is_valid_call_ref("0123456789abcdef"));
}

#[test]
fn mcp_config_resolves_defaults_and_limits() {
    let cfg = McpConfig::default();
    assert_eq!(cfg.max_private_workers, 2);
    assert_eq!(cfg.private_timeout_secs, 75);
    assert_eq!(resolve_contracts_origin(&cfg, None).unwrap(), None);
    assert_eq!(
        resolve_contracts_origin(&cfg, Some(" https://contracts.example.org ")).unwrap(),
        Some("https://contracts.example.org".into())
    );
    assert!(resolve_contracts_origin(&cfg, Some("http://insecure.example.org")).is_err());

    let default_dir = std::path::PathBuf::from("/tmp/oo-default-dir");
    assert_eq!(resolve_data_roots(&cfg, &[], &default_dir), vec![default_dir.clone()]);
    assert_eq!(
        resolve_data_roots(&cfg, &["/tmp/a".into(), "/tmp/a".into(), "/tmp/b".into()], &default_dir),
        vec![std::path::PathBuf::from("/tmp/a"), std::path::PathBuf::from("/tmp/b")]
    );
    assert_eq!(resolve_capability_file(&cfg, None), None);
    assert_eq!(
        resolve_capability_file(&cfg, Some("/tmp/caps.json")),
        Some(std::path::PathBuf::from("/tmp/caps.json"))
    );
    assert_eq!(resolve_max_private_workers(&cfg, Some(4)).unwrap(), 4);
    assert!(resolve_max_private_workers(&cfg, Some(0)).is_err());
    assert!(resolve_max_private_workers(&cfg, Some(9)).is_err());
    assert_eq!(resolve_private_timeout_secs(&cfg, Some(60)).unwrap(), 60);
    assert!(resolve_private_timeout_secs(&cfg, Some(0)).is_err());
    assert!(resolve_private_timeout_secs(&cfg, Some(301)).is_err());
}

#[test]
fn decorate_promotes_errors_without_relabeling_negative_findings() {
    let mut neg = make_result(
        json!({"conforms": false, "valid": false}).to_string(),
        Some(json!({"conforms": false, "valid": false})),
    );
    let s_neg = decorate_tool_result("onto_shacl", None, &mut neg, None);
    assert!(!s_neg.is_error);
    assert_ne!(neg.is_error, Some(true));

    let mut repo_err = make_result(
        json!({
            "error": "no ontology_dirs configured; set [general] ontology_dirs in config.toml or OPEN_ONTOLOGIES_ONTOLOGY_DIRS",
            "_diagnostic_stage": "custom.stage"
        })
        .to_string(),
        Some(json!({"error": "placeholder"})),
    );
    let s_repo = decorate_tool_result("onto_repo_list", None, &mut repo_err, None);
    assert!(s_repo.is_error);
    assert_eq!(s_repo.error_stage.as_deref(), Some("custom.stage"));
    assert_eq!(repo_err.is_error, Some(true));
    let ContentBlock::Text(tc) = &repo_err.content[0] else {
        panic!("expected text");
    };
    let parsed: Value = serde_json::from_str(&tc.text).unwrap();
    assert!(parsed.get("_diagnostic_stage").is_none());
    assert_eq!(parsed["error_code"], "repository_not_configured");
    assert_eq!(parsed["configuration_required"], true);
    assert_eq!(parsed["application_error"]["code"], "repository_not_configured");
    assert_eq!(repo_err.structured_content.as_ref().unwrap(), &parsed);
}

#[test]
fn decorate_summarizes_oversized_policy_denial_and_enforces_output_cap() {
    let mut results = Vec::new();
    for i in 0..300 {
        results.push(json!({
            "rule_name": "deny_example",
            "target": format!("https://example.org/item/{i:04}"),
            "effect": "deny",
            "fired": i < 5
        }));
    }
    let original = format!(
        "policy_denied: {}",
        json!({"verdict": "deny", "rule_results": results})
    );
    assert!(original.len() > POLICY_DETAIL_THRESHOLD);

    let mut denial = make_result(json!({"error": original}).to_string(), None);
    let summary = decorate_tool_result("onto_clear", None, &mut denial, None);
    assert!(summary.is_error);
    assert_eq!(denial.is_error, Some(true));
    let ContentBlock::Text(tc) = &denial.content[0] else {
        panic!("expected text");
    };
    assert!(tc.text.len() < POLICY_DETAIL_THRESHOLD);
    let parsed: Value = serde_json::from_str(&tc.text).unwrap();
    assert_eq!(parsed["error_code"], "policy_denied");
    assert_eq!(parsed["application_error"]["code"], "policy_denied");
    assert_eq!(parsed["policy_summary"]["evaluated_targets"], 300);
    assert_eq!(parsed["policy_summary"]["blocked_targets"], 5);
    assert_eq!(parsed["policy_summary"]["rule_evaluations"], 300);
    assert_eq!(
        parsed["policy_summary"]["representative_denials"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(
        parsed["policy_summary"]["original_error_sha256"],
        sha256_hex(original.as_bytes())
    );

    // > 10 MiB response triggers backend_output_limit
    let huge = "x".repeat(10 * 1024 * 1024 + 128);
    let mut huge_res = make_result(
        json!({"content": huge}).to_string(),
        Some(json!({"content": "large"})),
    );
    let huge_sum = decorate_tool_result("onto_query", None, &mut huge_res, None);
    assert!(huge_sum.is_error);
    assert_eq!(huge_sum.error_code.as_deref(), Some("backend_output_limit"));
    assert_eq!(huge_res.is_error, Some(true));
    let ContentBlock::Text(huge_tc) = &huge_res.content[0] else {
        panic!("expected text");
    };
    let huge_parsed: Value = serde_json::from_str(&huge_tc.text).unwrap();
    assert_eq!(huge_parsed["error_code"], "backend_output_limit");
    assert_eq!(huge_parsed["execution_outcome"], "unknown");
    assert_eq!(huge_parsed["retry_safe"], false);
    assert_eq!(huge_parsed["partial_results_available"], false);
    assert_eq!(huge_parsed["application_error"]["code"], "backend_output_limit");
    assert_eq!(huge_res.structured_content.as_ref().unwrap(), &huge_parsed);
}

#[test]
fn status_reports_capabilities_unknown_and_valid_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let db = StateDb::open(&tmp.path().join("state.db")).unwrap();
    let cache = open_ontologies::config::CacheConfig {
        dir: tmp.path().join("cache").to_string_lossy().into_owned(),
        ..Default::default()
    };
    let cap_path = tmp.path().join("caps.json");
    std::fs::write(
        &cap_path,
        json!({
            "checked_at": "2026-12-13T00:00:00Z",
            "backend_image_id": "2.1.0+local.test",
            "verified_shacl": true
        })
        .to_string(),
    )
    .unwrap();

    let server_with_caps = OpenOntologiesServer::new_with_repo_options(
        db.clone(),
        Arc::new(GraphStore::new()),
        None,
        Default::default(),
        cache.clone(),
        ToolFilter::default(),
        vec![],
    )
    .with_mcp_runtime_options(McpRuntimeOptions {
        capability_file: Some(cap_path),
        ..Default::default()
    });
    let st: Value = serde_json::from_str(&server_with_caps.status_json()).unwrap();
    assert_eq!(st["capabilities"]["inventory_status"], "operator_snapshot");
    assert_eq!(
        st["capabilities"]["tool_mode_dependencies"]["onto_shacl"]["verified"],
        "verified_shacl"
    );
    assert!(st["status_scope"].is_string());
    assert!(st["tool_count_scope"].is_string());

    let mut args = Map::new();
    args.insert("dry_run".into(), json!(true));
    let mut align_res = make_result(json!({"auto_applied": []}).to_string(), None);
    let s_align = decorate_tool_result("onto_align", Some(&args), &mut align_res, None);
    assert!(!s_align.is_error);
    let ContentBlock::Text(align_tc) = &align_res.content[0] else {
        panic!("expected text");
    };
    let align_val: Value = serde_json::from_str(&align_tc.text).unwrap();
    assert_eq!(align_val["dry_run"], true);
    assert!(align_val["confidence_semantics"].is_string());
}

#[tokio::test]
async fn server_call_tool_decorates_temporal_and_repo_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let db = StateDb::open(&tmp.path().join("state.db")).unwrap();
    let cache = open_ontologies::config::CacheConfig {
        dir: tmp.path().join("cache").to_string_lossy().into_owned(),
        ..Default::default()
    };
    let server = OpenOntologiesServer::new_with_repo_options(
        db,
        Arc::new(GraphStore::new()),
        None,
        Default::default(),
        cache,
        ToolFilter::default(),
        vec![],
    );

    let (mut client, pipe) = tokio::io::duplex(64 * 1024);
    let lines = [
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "test", "version": "1"}
            }
        })
        .to_string(),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {"name": "onto_temporal_query", "arguments": {"pattern": "?s ?p ?o"}}
        })
        .to_string(),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {"name": "onto_repo_list", "arguments": {}}
        })
        .to_string(),
    ];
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
    let mut replies = Vec::new();
    while replies.len() < 3 {
        let line = tokio::time::timeout(std::time::Duration::from_secs(10), reader.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        replies.push(serde_json::from_str::<Value>(&line).unwrap());
    }
    drop(reader);
    service.cancel().await.unwrap();

    let temporal_payload: Value =
        serde_json::from_str(replies[1]["result"]["content"][0]["text"].as_str().unwrap())
            .unwrap();
    assert_eq!(temporal_payload["scope"]["kind"], "temporal_named_graphs");
    assert_eq!(temporal_payload["scope"]["default_graph_included"], false);

    assert_eq!(replies[2]["result"]["isError"], true);
    let repo_payload: Value =
        serde_json::from_str(replies[2]["result"]["content"][0]["text"].as_str().unwrap())
            .unwrap();
    assert_eq!(repo_payload["error_code"], "repository_not_configured");
    assert_eq!(
        repo_payload["application_error"]["code"],
        "repository_not_configured"
    );
}

#[test]
fn top_level_code_is_projected_to_error_code_and_application_error() {
    let mut res = make_result(
        json!({
            "error": "Loaded store exceeds 10000 triples.",
            "code": "analysis_scope_required",
            "complete": false,
            "analysis_complete": false,
        })
        .to_string(),
        None,
    );
    let summary = decorate_tool_result("onto_defects", None, &mut res, None);
    assert!(summary.is_error);
    assert_eq!(res.is_error, Some(true));
    assert_eq!(
        summary.error_code.as_deref(),
        Some("analysis_scope_required")
    );
    let res_val = serde_json::to_value(&res).unwrap();
    let val: Value =
        serde_json::from_str(res_val["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(val["code"], "analysis_scope_required");
    assert_eq!(val["error_code"], "analysis_scope_required");
    assert_eq!(val["application_error"]["code"], "analysis_scope_required");
    assert_eq!(val["application_error"]["source"], "open_ontologies");
}
