// SPDX-FileCopyrightText: 2026 Fabio Rovai
// SPDX-License-Identifier: MIT
// Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)

//! MCP result decoration, oversized response / policy-denial bounding,
//! capability snapshots, and privacy-preserving call diagnostics.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

pub const MAX_INLINE_BYTES: usize = 1024 * 1024;
pub const MAX_MCP_OUTPUT_BYTES: usize = 10 * 1024 * 1024;
pub const POLICY_DETAIL_THRESHOLD: usize = 8 * 1024;
pub const CALL_REF_HEADER: &str = "X-Mcp-Call-Ref";

pub const STATUS_SCOPE: &str =
    "Core MCP service health; does not imply every optional tool/mode is ready.";
pub const TOOL_COUNT_SCOPE: &str = "Server catalog before frontend profile filtering. Use tools/list at the selected endpoint for its actual catalog; tool_surface describes this server's active profile.";

static ERROR_SEQUENCE: AtomicU64 = AtomicU64::new(1);

/// Validated correlation reference extracted strictly from trusted loopback HTTP requests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustedCallRef(pub String);

/// Generic, host-agnostic runtime options controlling optional MCP catalogs,
/// data-root scoping, capability inventory files, and bounded private workers.
#[derive(Clone, Debug)]
pub struct McpRuntimeOptions {
    pub contracts_origin: Option<String>,
    pub data_roots: Vec<PathBuf>,
    pub capability_file: Option<PathBuf>,
    pub max_private_workers: usize,
    pub private_timeout_secs: u64,
}

impl Default for McpRuntimeOptions {
    fn default() -> Self {
        Self {
            contracts_origin: None,
            data_roots: Vec::new(),
            capability_file: None,
            max_private_workers: 2,
            private_timeout_secs: 75,
        }
    }
}

/// Bounded diagnostic summary recorded for a single MCP tool execution.
#[derive(Clone, Debug)]
pub struct CallDiagnosticSummary {
    pub is_error: bool,
    pub result_bytes: usize,
    pub error_code: Option<String>,
    pub error_stage: Option<String>,
    pub error_sha256: Option<String>,
    pub error_bytes: Option<usize>,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn is_valid_call_ref(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Validate that an optional contracts origin is a pure `https://host[:port]` origin
/// with no userinfo, path, query, or fragment.
pub fn valid_contract_origin(origin: &str) -> bool {
    if origin.is_empty() {
        return true;
    }
    let Some(rest) = origin.strip_prefix("https://") else {
        return false;
    };
    if rest.is_empty()
        || rest.contains(['@', '/', '?', '#'])
        || origin.bytes().any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return false;
    }
    if rest.starts_with('[') {
        let Some(end) = rest.find(']') else {
            return false;
        };
        let host = &rest[1..end];
        if host.is_empty() || host.parse::<std::net::Ipv6Addr>().is_err() {
            return false;
        }
        let tail = &rest[end + 1..];
        if !tail.is_empty() {
            let Some(port) = tail.strip_prefix(':') else {
                return false;
            };
            if port.parse::<u16>().ok().filter(|&p| p > 0).is_none() {
                return false;
            }
        }
        return true;
    }
    let (host, port_opt) = match rest.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (rest, None),
    };
    if host.is_empty()
        || host.contains([':', '<', '>', '"', '\'', '{', '}', '|', '\\', '^', '`'])
    {
        return false;
    }
    if let Some(port) = port_opt
        && port.parse::<u16>().ok().filter(|&p| p > 0).is_none()
    {
        return false;
    }
    true
}

/// Extract a loopback-validated correlation reference from request extensions.
pub fn extract_call_ref(ext: &rmcp::model::Extensions) -> Option<String> {
    let parts = ext.get::<axum::http::request::Parts>()?;
    if let Some(trusted) = parts.extensions.get::<TrustedCallRef>() {
        return Some(trusted.0.clone());
    }
    let mut vals = parts.headers.get_all(CALL_REF_HEADER).iter();
    let first = vals.next()?;
    if vals.next().is_some() {
        return None;
    }
    let s = first.to_str().ok()?;
    is_valid_call_ref(s).then(|| s.to_string())
}

/// Read an optional operator-maintained capability inventory file cleanly.
pub fn build_capabilities_json(capability_file: Option<&Path>) -> Value {
    let unknown = json!({
        "inventory_status": "unknown",
        "note": "No readable container inventory; core status does not prove optional dependencies are installed or loaded.",
        "optional_modes": [
            "verified SHACL (oo-shacl)",
            "proof certification (oo-cert)",
            "classical planning (Fast Downward)",
            "external SMT/FOL (Z3/Vampire)",
            "clinical crosswalk data",
            "semantic search embedding model"
        ]
    });
    let Some(path) = capability_file else {
        return unknown;
    };
    let Ok(file) = std::fs::File::open(path) else {
        return unknown;
    };
    let mut buf = Vec::new();
    if file
        .take((MAX_INLINE_BYTES as u64) + 1)
        .read_to_end(&mut buf)
        .is_err()
        || buf.len() > MAX_INLINE_BYTES
    {
        return unknown;
    }
    let Ok(Value::Object(mut obj)) = serde_json::from_slice::<Value>(&buf) else {
        return unknown;
    };
    let has_checked_at = obj
        .get("checked_at")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty());
    let has_image_id = obj
        .get("backend_image_id")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty());
    if !has_checked_at || !has_image_id {
        return unknown;
    }
    obj.insert("inventory_status".into(), json!("operator_snapshot"));
    obj.insert(
        "freshness".into(),
        json!("Point-in-time container inventory, not continuous monitoring; refresh after image/config/resource changes. Presence alone does not prove successful execution."),
    );
    obj.insert(
        "tool_mode_dependencies".into(),
        json!({
            "onto_shacl": {"builtin": "No external SHACL checker required", "verified": "verified_shacl"},
            "onto_reason": {"builtin": "Built-in reasoning remains available; engine fragment/budget limits still apply", "certificate_checking": "proof_certification"},
            "onto_plan_classical": ["classical_planning"],
            "onto_fol_model": {"z3": "external_smt", "other_solvers": "Not inventoried"},
            "onto_fol_prove": {"vampire": "external_fol", "other_provers": "Not inventoried"},
            "onto_crosswalk": ["clinical_crosswalk"],
            "onto_validate_clinical": ["clinical_crosswalk"],
            "onto_search": ["semantic_search"]
        }),
    );
    Value::Object(obj)
}

fn preview(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes.min(s.len());
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

/// Summarize oversized `policy_denied: { ... }` structured rejection reports
/// so multi-thousand-target denials do not hit MCP message limits.
pub fn summarize_policy_denial(p: &mut Map<String, Value>) -> bool {
    let Some(original) = p.get("error").and_then(Value::as_str).map(str::to_string) else {
        return false;
    };
    if original.len() <= POLICY_DETAIL_THRESHOLD || !original.starts_with("policy_denied: ") {
        return false;
    }
    let Some(raw_json) = original.strip_prefix("policy_denied: ") else {
        return false;
    };
    let Ok(report) = serde_json::from_str::<Value>(raw_json) else {
        return false;
    };
    if report.get("verdict").and_then(Value::as_str) != Some("deny") {
        return false;
    }
    let Some(results) = report.get("rule_results").and_then(Value::as_array) else {
        return false;
    };
    if results.is_empty() {
        return false;
    }

    let mut targets = HashSet::new();
    let mut blocked = HashSet::new();
    let mut examples = Vec::new();
    for entry in results {
        let Some(rule) = entry.get("rule_name").and_then(Value::as_str) else {
            return false;
        };
        let Some(target) = entry.get("target").and_then(Value::as_str) else {
            return false;
        };
        let Some(effect) = entry.get("effect").and_then(Value::as_str) else {
            return false;
        };
        let Some(fired) = entry.get("fired").and_then(Value::as_bool) else {
            return false;
        };
        if rule.is_empty() || target.is_empty() || (effect != "allow" && effect != "deny") {
            return false;
        }
        targets.insert(target.to_string());
        if effect == "deny" && fired {
            if !blocked.contains(target) && examples.len() < 3 {
                examples.push(json!({
                    "rule_name": preview(rule, 128),
                    "target": preview(target, 512),
                    "rule_name_truncated": rule.len() > 128,
                    "target_truncated": target.len() > 512,
                    "effect": "deny",
                    "fired": true,
                }));
            }
            blocked.insert(target.to_string());
        }
    }
    if blocked.is_empty() {
        return false;
    }
    let hash = sha256_hex(original.as_bytes());
    p.insert(
        "error".into(),
        json!(format!(
            "policy_denied: native mutation guard rejected the transaction; {} of {} evaluated targets blocked ({} rule evaluations). Details summarized.",
            blocked.len(),
            targets.len(),
            results.len()
        )),
    );
    p.insert("error_code".into(), json!("policy_denied"));
    p.insert("verdict".into(), json!("deny"));
    let omitted = results.len().saturating_sub(examples.len());
    p.insert(
        "policy_summary".into(),
        json!({
            "evaluated_targets": targets.len(),
            "blocked_targets": blocked.len(),
            "rule_evaluations": results.len(),
            "representative_denials": examples,
            "omitted_rule_results": omitted,
            "details_truncated": true,
            "original_error_bytes": original.len(),
            "original_error_sha256": hash,
            "scope": "native policy report; does not claim rollback of every higher-level side effect",
        }),
    );
    tracing::info!(
        targets = targets.len(),
        blocked = blocked.len(),
        rule_evaluations = results.len(),
        original_error_bytes = original.len(),
        original_error_sha256 = %hash,
        "summarized native policy denial"
    );
    true
}

fn enrich_error_payload(tool_name: &str, p: &mut Map<String, Value>) -> bool {
    let mut changed = summarize_policy_denial(p);
    let problem = p
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();

    if tool_name == "onto_search" || tool_name == "onto_embed" {
        if problem.starts_with("Compiled without embeddings feature.") {
            p.insert("error_code".into(), json!("feature_unavailable"));
            p.insert("dependency".into(), json!("embeddings_feature"));
            p.insert(
                "hint".into(),
                json!("This native build lacks embeddings support; model files alone cannot enable it. Select a qualified image built with the embeddings feature."),
            );
            changed = true;
        } else if problem.starts_with("Embedding model not loaded.")
            || problem.starts_with("No embeddings loaded.")
        {
            let (dependency, hint) = if problem.starts_with("No embeddings loaded.") {
                (
                    "embedding_index",
                    "The backend has no usable index. Explicitly run onto_embed after configuring/loading its model; inspect the requested search mode and onto_status capability inventory.",
                )
            } else {
                (
                    "embedding_model",
                    "Load the configured model inside the backend process; downloading files alone does not initialize an already-running process. Then explicitly run onto_embed to build an index.",
                )
            };
            p.insert("error_code".into(), json!("dependency_unavailable"));
            p.insert("dependency".into(), json!(dependency));
            p.insert("hint".into(), json!(hint));
            p.insert("configuration_required".into(), json!(true));
            changed = true;
        }
    }

    if matches!(
        tool_name,
        "onto_crosswalk" | "onto_enrich" | "onto_validate_clinical"
    ) && problem.starts_with("Crosswalks not loaded:")
    {
        p.insert("error_code".into(), json!("dependency_unavailable"));
        p.insert("dependency".into(), json!("clinical_crosswalk"));
        p.insert("configuration_required".into(), json!(true));
        p.insert(
            "hint".into(),
            json!("Provision and verify the clinical mapping Parquet at the path expected by this engine. Missing or unreadable data is not an empty mapping result; sample mappings are not validated clinical guidance."),
        );
        changed = true;
    }

    if tool_name == "onto_repo_list"
        && problem
            == "no ontology_dirs configured; set [general] ontology_dirs in config.toml or OPEN_ONTOLOGIES_ONTOLOGY_DIRS"
    {
        p.insert("error_code".into(), json!("repository_not_configured"));
        p.insert("configuration_required".into(), json!(true));
        p.insert(
            "hint".into(),
            json!("Configure [general] ontology_dirs or OPEN_ONTOLOGIES_ONTOLOGY_DIRS (for example a managed /data/ontologies directory). Compilation cache is not a source repository and is not searched automatically. Use onto_cache_list for compiled-cache entries."),
        );
        changed = true;
    }

    let resolved_code = p
        .get("error_code")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            p.get("code")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        })
        .map(str::to_string);

    if let Some(code) = resolved_code {
        if !p
            .get("error_code")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
        {
            p.insert("error_code".into(), json!(code));
            changed = true;
        }
        if !p.contains_key("application_error") {
            p.insert(
                "application_error".into(),
                json!({
                    "code": code,
                    "source": "open_ontologies",
                }),
            );
            changed = true;
        }
    }

    changed
}

fn serialized_size(result: &CallToolResult) -> usize {
    serde_json::to_vec(result)
        .map(|v| v.len())
        .unwrap_or(usize::MAX)
}

/// Enforce the 10 MiB MCP output cap, promote JSON `error` payloads to `isError`,
/// summarize large `policy_denied` outputs, and attach non-error scope/metadata fields.
pub fn decorate_tool_result(
    tool_name: &str,
    args: Option<&Map<String, Value>>,
    result: &mut CallToolResult,
    capability_file: Option<&Path>,
) -> CallDiagnosticSummary {
    let raw_bytes = serialized_size(result);
    if raw_bytes > MAX_MCP_OUTPUT_BYTES {
        let limit_payload = json!({
            "error": "The tool response exceeded the 10 MiB MCP output limit. Execution outcome is unknown; do not automatically retry mutations.",
            "error_code": "backend_output_limit",
            "execution_outcome": "unknown",
            "retry_safe": false,
            "partial_results_available": false,
            "application_error": {
                "code": "backend_output_limit",
                "source": "open_ontologies",
            }
        });
        let limit_text = limit_payload.to_string();
        let err_msg = limit_payload["error"].as_str().unwrap_or_default().to_string();
        result.content = vec![ContentBlock::text(limit_text)];
        result.is_error = Some(true);
        if result.structured_content.is_some() {
            result.structured_content = Some(limit_payload);
        }
        return CallDiagnosticSummary {
            is_error: true,
            result_bytes: serialized_size(result),
            error_code: Some("backend_output_limit".into()),
            error_stage: Some("backend.read_response".into()),
            error_sha256: Some(sha256_hex(err_msg.as_bytes())),
            error_bytes: Some(err_msg.len()),
        };
    }

    if result.content.len() == 1
        && let ContentBlock::Text(tc) = &result.content[0]
        && let Ok(Value::Object(mut p)) = serde_json::from_str::<Value>(&tc.text)
    {
        let has_error = p
            .get("error")
            .is_some_and(|v| !v.is_null() && v.as_str() != Some(""));
        if has_error {
            result.is_error = Some(true);
            let popped_stage = p
                .remove("_diagnostic_stage")
                .and_then(|v| v.as_str().map(str::to_string));
            let changed = enrich_error_payload(tool_name, &mut p) || popped_stage.is_some();
            let error_code = p
                .get("error_code")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| Some("tool_execution_error".to_string()));
            let error_msg = p
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| p.get("error").map(Value::to_string).unwrap_or_default());
            if changed {
                let updated_val = Value::Object(p);
                let updated_text = updated_val.to_string();
                result.content[0] = ContentBlock::text(updated_text);
                if result.structured_content.is_some() {
                    result.structured_content = Some(updated_val);
                }
            }
            return CallDiagnosticSummary {
                is_error: true,
                result_bytes: serialized_size(result),
                error_code,
                error_stage: Some(popped_stage.unwrap_or_else(|| "adapter.result".to_string())),
                error_sha256: Some(sha256_hex(error_msg.as_bytes())),
                error_bytes: Some(error_msg.len()),
            };
        }

        if result.is_error != Some(true) {
            let mut changed = false;
            match tool_name {
                "onto_align" => {
                    if !p.contains_key("dry_run") {
                        let dry_run = args
                            .and_then(|a| a.get("dry_run"))
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        p.insert("dry_run".into(), json!(dry_run));
                        changed = true;
                    }
                    if !p.contains_key("confidence_semantics") {
                        p.insert(
                            "confidence_semantics".into(),
                            json!("Similarity/fusion score, not a calibrated probability of semantic equivalence. Review evidence coverage independently."),
                        );
                        changed = true;
                    }
                }
                "onto_temporal_query" => {
                    p.insert(
                        "scope".into(),
                        json!({
                            "kind": "temporal_named_graphs",
                            "default_graph_included": false,
                            "complete_refers_to": "selected temporal named graphs only",
                            "note": "An empty result does not establish absence from the default graph. Use onto_query for default-graph data."
                        }),
                    );
                    changed = true;
                }
                "onto_status" => {
                    if !p.contains_key("status_scope") {
                        p.insert("status_scope".into(), json!(STATUS_SCOPE));
                        changed = true;
                    }
                    if !p.contains_key("tool_count_scope") {
                        p.insert("tool_count_scope".into(), json!(TOOL_COUNT_SCOPE));
                        changed = true;
                    }
                    if !p.contains_key("capabilities") {
                        p.insert(
                            "capabilities".into(),
                            build_capabilities_json(capability_file),
                        );
                        changed = true;
                    }
                }
                _ => {}
            }
            if changed {
                let updated_val = Value::Object(p);
                let updated_text = updated_val.to_string();
                result.content[0] = ContentBlock::text(updated_text);
                if result.structured_content.is_some() {
                    result.structured_content = Some(updated_val);
                }
            }
            return CallDiagnosticSummary {
                is_error: false,
                result_bytes: serialized_size(result),
                error_code: None,
                error_stage: None,
                error_sha256: None,
                error_bytes: None,
            };
        }
    }

    let is_error = result.is_error == Some(true);
    if is_error {
        let fallback = result
            .content
            .first()
            .and_then(|c| match c {
                ContentBlock::Text(tc) => Some(tc.text.as_str()),
                _ => None,
            })
            .unwrap_or("MCP tool execution failed");
        CallDiagnosticSummary {
            is_error: true,
            result_bytes: raw_bytes,
            error_code: Some("tool_execution_error".into()),
            error_stage: Some("adapter.result".into()),
            error_sha256: Some(sha256_hex(fallback.as_bytes())),
            error_bytes: Some(fallback.len()),
        }
    } else {
        CallDiagnosticSummary {
            is_error: false,
            result_bytes: raw_bytes,
            error_code: None,
            error_stage: None,
            error_sha256: None,
            error_bytes: None,
        }
    }
}

fn safe_format_hint(args: Option<&Map<String, Value>>, key: &str) -> &'static str {
    let Some(val) = args.and_then(|a| a.get(key)) else {
        return "unspecified";
    };
    let Some(s) = val.as_str() else {
        return "invalid_type";
    };
    if s.len() > 16 {
        return "unrecognized";
    }
    match s.to_ascii_lowercase().as_str() {
        "turtle" => "turtle",
        "ntriples" => "ntriples",
        "rdfxml" => "rdfxml",
        "nquads" => "nquads",
        "trig" => "trig",
        "jsonld" => "jsonld",
        "ofn" => "ofn",
        "functional" if key == "to" => "functional",
        _ => "unrecognized",
    }
}

/// Emit a bounded, privacy-preserving INFO diagnostic summary per `tools/call`.
/// Never emits raw arguments, error text, file paths, or RDF triples.
pub fn log_tool_call(
    known_tool: bool,
    tool_name: &str,
    duration_ms: u64,
    call_ref: Option<&str>,
    args: Option<&Map<String, Value>>,
    summary: &CallDiagnosticSummary,
) {
    let safe_tool = if known_tool { tool_name } else { "unlisted_tool" };
    let (source_format, target_format) = if safe_tool == "onto_convert" {
        (
            Some(safe_format_hint(args, "from")),
            Some(safe_format_hint(args, "to")),
        )
    } else {
        (None, None)
    };
    if summary.is_error {
        let seq = ERROR_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let error_ref = format!("oo-{seq}");
        tracing::info!(
            tool = safe_tool,
            adapter_error = true,
            is_error = summary.is_error,
            result_bytes = summary.result_bytes,
            duration_ms = duration_ms,
            call_ref = call_ref.unwrap_or(""),
            source_format_hint = source_format.unwrap_or(""),
            target_format = target_format.unwrap_or(""),
            error_code = summary.error_code.as_deref().unwrap_or("unclassified_error"),
            error_stage = summary.error_stage.as_deref().unwrap_or("adapter.adapt"),
            error_ref = %error_ref,
            error_sha256 = summary.error_sha256.as_deref().unwrap_or(""),
            error_bytes = summary.error_bytes.unwrap_or(0),
            "adapted MCP call"
        );
    } else {
        tracing::info!(
            tool = safe_tool,
            adapter_error = false,
            is_error = false,
            result_bytes = summary.result_bytes,
            duration_ms = duration_ms,
            call_ref = call_ref.unwrap_or(""),
            source_format_hint = source_format.unwrap_or(""),
            target_format = target_format.unwrap_or(""),
            "adapted MCP call"
        );
    }
}
