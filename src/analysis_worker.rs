// SPDX-FileCopyrightText: 2026 Fabio Rovai
// SPDX-License-Identifier: MIT
// Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)

//! Bounded subprocess worker for expensive request-scoped ontology analyses
//! (`onto_defects` and `onto_classify_el`).
//!
//! Snapshots the selected scope (inline Turtle, named graph, or shared store
//! within row/byte limits) into N-Triples, then runs the analysis inside a
//! child process bounded by a wall-clock deadline (`1..=20` seconds, default
//! `15`), `kill_on_drop(true)`, and on Linux `PR_SET_PDEATHSIG(SIGKILL)` +
//! `RLIMIT_AS`.

use std::collections::HashSet;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use oxigraph::model::{GraphNameRef, NamedNodeRef};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};

use crate::graph::GraphStore;

pub const WORKER_ARG: &str = "--internal-analysis-worker";
pub const DEFAULT_MAX_SECONDS: u64 = 15;
pub const MAX_ALLOWED_SECONDS: u64 = 20;
pub const MAX_ANALYSIS_ROWS: usize = 10_000;
pub const MAX_ANALYSIS_NT_BYTES: usize = 4 * 1024 * 1024;
const MAX_IPC_INPUT_BYTES: usize = 6 * 1024 * 1024;
const MAX_IPC_RESULT_BYTES: usize = 10 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum AnalysisOp {
    Defects { limit: usize },
    ClassifyEl,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WorkerRequest {
    op: AnalysisOp,
    nt_payload: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WorkerResponse {
    ok: bool,
    payload: Option<String>,
    error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AnalysisScopeMeta {
    pub kind: &'static str,
    pub selected_rows: usize,
    pub graph_iri: Option<String>,
    pub snapshot_semantics: &'static str,
    pub completeness_scope: &'static str,
}

#[derive(Debug)]
pub enum AnalysisError {
    InvalidArguments(String),
    ScopeRequired(String),
    DeadlineExceeded { max_seconds: u64 },
    Internal(String),
}

impl AnalysisError {
    pub fn to_error_json(&self) -> String {
        match self {
            AnalysisError::InvalidArguments(msg) => serde_json::json!({
                "error": msg,
                "code": "invalid_arguments",
                "error_code": "invalid_arguments",
                "complete": false,
                "analysis_complete": false,
            })
            .to_string(),
            AnalysisError::ScopeRequired(msg) => serde_json::json!({
                "error": msg,
                "code": "analysis_scope_required",
                "error_code": "analysis_scope_required",
                "complete": false,
                "analysis_complete": false,
            })
            .to_string(),
            AnalysisError::DeadlineExceeded { max_seconds } => serde_json::json!({
                "error": format!("Bounded analysis exceeded max_seconds ({max_seconds}s) and the worker was terminated."),
                "code": "analysis_deadline_exceeded",
                "error_code": "analysis_deadline_exceeded",
                "complete": false,
                "analysis_complete": false,
                "partial_results_available": false,
                "max_seconds": max_seconds,
            })
            .to_string(),
            AnalysisError::Internal(msg) => serde_json::json!({
                "error": msg,
                "code": "analysis_worker_failed",
                "error_code": "analysis_worker_failed",
                "complete": false,
                "analysis_complete": false,
            })
            .to_string(),
        }
    }
}

pub fn validate_max_seconds(raw: Option<u64>) -> Result<u64, AnalysisError> {
    let secs = raw.unwrap_or(DEFAULT_MAX_SECONDS);
    if secs == 0 || secs > MAX_ALLOWED_SECONDS {
        return Err(AnalysisError::InvalidArguments(format!(
            "max_seconds must be between 1 and {MAX_ALLOWED_SECONDS}, got {secs}."
        )));
    }
    Ok(secs)
}

/// Snapshot triples from a parsed inline document into N-Triples within row and byte limits.
pub fn snapshot_inline_turtle(
    turtle: &str,
    max_inline_bytes: usize,
) -> Result<(String, AnalysisScopeMeta), AnalysisError> {
    if turtle.len() > max_inline_bytes {
        return Err(AnalysisError::InvalidArguments(format!(
            "Inline ontology_turtle exceeds {} bytes.",
            max_inline_bytes
        )));
    }
    let (quads, _) = GraphStore::parse_inline_document_with_prefixes("turtle", turtle)
        .map_err(|e| AnalysisError::InvalidArguments(e.to_string()))?;
    if GraphStore::quads_have_file_iri(&quads) {
        return Err(AnalysisError::InvalidArguments(
            "Inline ontology_turtle must not contain file:// IRIs.".to_string(),
        ));
    }
    let mut nt = String::new();
    let mut seen: HashSet<(String, String, String)> = HashSet::new();
    for q in quads {
        let triple = (
            q.subject.to_string(),
            q.predicate.to_string(),
            q.object.to_string(),
        );
        if !seen.insert(triple.clone()) {
            continue;
        }
        if seen.len() > MAX_ANALYSIS_ROWS {
            return Err(AnalysisError::ScopeRequired(format!(
                "Inline ontology_turtle exceeds the bounded analysis limit of {MAX_ANALYSIS_ROWS} triples."
            )));
        }
        append_nt_line(&mut nt, &triple.0, &triple.1, &triple.2)?;
    }
    Ok((
        nt,
        AnalysisScopeMeta {
            kind: "inline_ontology_turtle",
            selected_rows: seen.len(),
            graph_iri: None,
            snapshot_semantics: "inline_request_document",
            completeness_scope: "scoped_input_only",
        },
    ))
}

/// Snapshot triples from a single named graph in the shared store within row and byte limits.
pub fn snapshot_named_graph(
    graph: &Arc<GraphStore>,
    graph_iri: &str,
) -> Result<(String, AnalysisScopeMeta), AnalysisError> {
    let validated = crate::rdf_bindings::iri(graph_iri)
        .map_err(|e| AnalysisError::InvalidArguments(format!("Invalid graph_iri: {e}")))?;
    let bare = validated.as_str();
    let named = NamedNodeRef::new_unchecked(bare);
    let mut nt = String::new();
    let mut count = 0usize;
    let res: Result<(), AnalysisError> = graph
        .with_read_transaction(|tx| {
            for quad in tx.quads_for_pattern(None, None, None, Some(GraphNameRef::NamedNode(named)))
            {
                let q = quad.map_err(|e| anyhow::anyhow!("store read error: {e}"))?;
                count += 1;
                if count > MAX_ANALYSIS_ROWS {
                    return Err(anyhow::anyhow!("__SCOPE_LIMIT_ROWS__"));
                }
                let s = q.subject.to_string();
                let p = q.predicate.to_string();
                let o = q.object.to_string();
                if nt.len() + s.len() + p.len() + o.len() + 5 > MAX_ANALYSIS_NT_BYTES {
                    return Err(anyhow::anyhow!("__SCOPE_LIMIT_BYTES__"));
                }
                nt.push_str(&s);
                nt.push(' ');
                nt.push_str(&p);
                nt.push(' ');
                nt.push_str(&o);
                nt.push_str(" .\n");
            }
            Ok(())
        })
        .map_err(|e| map_snapshot_err(e, Some(bare)));
    res?;
    Ok((
        nt,
        AnalysisScopeMeta {
            kind: "named_graph",
            selected_rows: count,
            graph_iri: Some(bare.to_string()),
            snapshot_semantics: "single_graph_snapshot",
            completeness_scope: "scoped_input_only",
        },
    ))
}

/// Snapshot triples from the shared store (default + named graphs union) within row and byte limits.
pub fn snapshot_shared_store(
    graph: &Arc<GraphStore>,
) -> Result<(String, AnalysisScopeMeta), AnalysisError> {
    let mut nt = String::new();
    let mut seen: HashSet<(String, String, String)> = HashSet::new();
    let res: Result<(), AnalysisError> = graph
        .with_read_transaction(|tx| {
            for quad in tx.quads_for_pattern(None, None, None, None) {
                let q = quad.map_err(|e| anyhow::anyhow!("store read error: {e}"))?;
                let triple = (
                    q.subject.to_string(),
                    q.predicate.to_string(),
                    q.object.to_string(),
                );
                if !seen.insert(triple.clone()) {
                    continue;
                }
                if seen.len() > MAX_ANALYSIS_ROWS {
                    return Err(anyhow::anyhow!("__SCOPE_LIMIT_ROWS__"));
                }
                if nt.len() + triple.0.len() + triple.1.len() + triple.2.len() + 5
                    > MAX_ANALYSIS_NT_BYTES
                {
                    return Err(anyhow::anyhow!("__SCOPE_LIMIT_BYTES__"));
                }
                nt.push_str(&triple.0);
                nt.push(' ');
                nt.push_str(&triple.1);
                nt.push(' ');
                nt.push_str(&triple.2);
                nt.push_str(" .\n");
            }
            Ok(())
        })
        .map_err(|e| map_snapshot_err(e, None));
    res?;
    Ok((
        nt,
        AnalysisScopeMeta {
            kind: "loaded_store",
            selected_rows: seen.len(),
            graph_iri: None,
            snapshot_semantics: "shared_store_union_snapshot",
            completeness_scope: "loaded_store_within_row_limit",
        },
    ))
}

fn append_nt_line(nt: &mut String, s: &str, p: &str, o: &str) -> Result<(), AnalysisError> {
    if nt.len() + s.len() + p.len() + o.len() + 5 > MAX_ANALYSIS_NT_BYTES {
        return Err(AnalysisError::ScopeRequired(format!(
            "Selected analysis scope exceeds the {MAX_ANALYSIS_NT_BYTES}-byte N-Triples limit; narrow with ontology_turtle or graph_iri."
        )));
    }
    nt.push_str(s);
    nt.push(' ');
    nt.push_str(p);
    nt.push(' ');
    nt.push_str(o);
    nt.push_str(" .\n");
    Ok(())
}

fn map_snapshot_err(err: anyhow::Error, graph_iri: Option<&str>) -> AnalysisError {
    let msg = err.to_string();
    if msg.contains("__SCOPE_LIMIT_ROWS__") {
        let target = graph_iri
            .map(|g| format!("Named graph <{g}>"))
            .unwrap_or_else(|| "Loaded store".to_string());
        AnalysisError::ScopeRequired(format!(
            "{target} exceeds the bounded analysis limit of {MAX_ANALYSIS_ROWS} triples; pass a smaller ontology_turtle or narrower graph_iri."
        ))
    } else if msg.contains("__SCOPE_LIMIT_BYTES__") {
        let target = graph_iri
            .map(|g| format!("Named graph <{g}>"))
            .unwrap_or_else(|| "Loaded store".to_string());
        AnalysisError::ScopeRequired(format!(
            "{target} exceeds the bounded analysis limit of {MAX_ANALYSIS_NT_BYTES} bytes; pass a smaller ontology_turtle or narrower graph_iri."
        ))
    } else {
        AnalysisError::Internal(msg)
    }
}

fn resolve_worker_exe() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("OPEN_ONTOLOGIES_WORKER_BIN") {
        if !p.is_empty() {
            return Some(PathBuf::from(p));
        }
    }
    let exe = std::env::current_exe().ok()?;
    let stem = exe.file_stem()?.to_string_lossy();
    if stem == "open-ontologies" || stem.starts_with("open-ontologies-native") {
        Some(exe)
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
fn bound_process(command: &mut Command) {
    const MEMORY: libc::rlim_t = 1 << 30;
    unsafe {
        let parent = libc::getpid();
        command.pre_exec(move || {
            if libc::prctl(
                libc::PR_SET_PDEATHSIG,
                libc::SIGKILL as libc::c_ulong,
                0 as libc::c_ulong,
                0 as libc::c_ulong,
                0 as libc::c_ulong,
            ) != 0
            {
                return Err(io::Error::last_os_error());
            }
            if libc::getppid() != parent {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let mut memory = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            if libc::getrlimit(libc::RLIMIT_AS, &mut memory) != 0 {
                return Err(io::Error::last_os_error());
            }
            let cap = MEMORY.min(memory.rlim_cur).min(memory.rlim_max);
            let memory = libc::rlimit {
                rlim_cur: cap,
                rlim_max: cap,
            };
            let core = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            if libc::setrlimit(libc::RLIMIT_AS, &memory) != 0
                || libc::setrlimit(libc::RLIMIT_CORE, &core) != 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

fn execute_in_process(op: AnalysisOp, nt_payload: String) -> Result<String, String> {
    let graph = Arc::new(GraphStore::new());
    if !nt_payload.trim().is_empty() {
        graph
            .load_turtle(&nt_payload, None)
            .map_err(|e| format!("worker load_turtle failed: {e}"))?;
    }
    match op {
        AnalysisOp::Defects { limit } => {
            crate::defects::Defects::check_with_limit(&graph, limit).map_err(|e| e.to_string())
        }
        AnalysisOp::ClassifyEl => {
            let report = crate::classify_el::classify(&graph).map_err(|e| e.to_string())?;
            serde_json::to_string(&report).map_err(|e| format!("serialization: {e}"))
        }
    }
}

async fn exchange_worker(child: &mut Child, request_bytes: Vec<u8>) -> Result<String, AnalysisError> {
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| AnalysisError::Internal("worker stdin is not piped".to_string()))?;
    stdin
        .write_all(&request_bytes)
        .await
        .map_err(|e| AnalysisError::Internal(format!("worker stdin write failed: {e}")))?;
    drop(stdin);

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| AnalysisError::Internal("worker stdout is not piped".to_string()))?;
    let mut reader = BufReader::new(stdout.take((MAX_IPC_RESULT_BYTES + 1024) as u64));
    let mut line = Vec::new();
    let n = reader
        .read_until(b'\n', &mut line)
        .await
        .map_err(|e| AnalysisError::Internal(format!("worker stdout read failed: {e}")))?;
    if n == 0 {
        return Err(AnalysisError::Internal(
            "Analysis worker exited before returning a response.".to_string(),
        ));
    }
    let status = child
        .wait()
        .await
        .map_err(|e| AnalysisError::Internal(format!("worker wait failed: {e}")))?;
    if !status.success() {
        return Err(AnalysisError::Internal(format!(
            "Analysis worker exited with status {status}."
        )));
    }
    let resp: WorkerResponse = serde_json::from_slice(&line)
        .map_err(|e| AnalysisError::Internal(format!("worker response decode failed: {e}")))?;
    if resp.ok {
        resp.payload.ok_or_else(|| {
            AnalysisError::Internal("Analysis worker returned empty payload.".to_string())
        })
    } else {
        Err(AnalysisError::Internal(resp.error.unwrap_or_else(|| {
            "Analysis worker reported an error.".to_string()
        })))
    }
}

/// Run an analysis operation within `max_seconds`, using an isolated child
/// process whenever the `open-ontologies` binary is available, and stamping
/// scope and completeness metadata onto the JSON response.
pub async fn run_bounded_analysis(
    op: AnalysisOp,
    nt_payload: String,
    scope: AnalysisScopeMeta,
    max_seconds: u64,
    stamp_complete_true: bool,
) -> Result<String, AnalysisError> {
    let deadline = Duration::from_secs(max_seconds);
    let raw_json = if let Some(exe) = resolve_worker_exe() {
        let req = WorkerRequest { op, nt_payload };
        let req_bytes = serde_json::to_vec(&req)
            .map_err(|e| AnalysisError::Internal(format!("worker request encode failed: {e}")))?;
        if req_bytes.len() > MAX_IPC_INPUT_BYTES {
            return Err(AnalysisError::ScopeRequired(
                "Encoded analysis worker input exceeds limit.".to_string(),
            ));
        }
        let mut command = Command::new(exe);
        command
            .arg(WORKER_ARG)
            .current_dir(std::env::temp_dir())
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(target_os = "linux")]
        bound_process(&mut command);
        let mut child = command
            .spawn()
            .map_err(|e| AnalysisError::Internal(format!("failed to spawn analysis worker: {e}")))?;

        match tokio::time::timeout(deadline, exchange_worker(&mut child, req_bytes)).await {
            Ok(res) => res?,
            Err(_) => {
                let _ = child.start_kill();
                let _ = child.wait().await;
                return Err(AnalysisError::DeadlineExceeded { max_seconds });
            }
        }
    } else {
        // Fallback for unit-test binaries that do not dispatch WORKER_ARG.
        match tokio::time::timeout(
            deadline,
            tokio::task::spawn_blocking(move || execute_in_process(op, nt_payload)),
        )
        .await
        {
            Ok(Ok(Ok(s))) => s,
            Ok(Ok(Err(e))) => return Err(AnalysisError::Internal(e)),
            Ok(Err(e)) => return Err(AnalysisError::Internal(format!("worker task failed: {e}"))),
            Err(_) => return Err(AnalysisError::DeadlineExceeded { max_seconds }),
        }
    };

    let mut val: serde_json::Value = serde_json::from_str(&raw_json)
        .map_err(|e| AnalysisError::Internal(format!("invalid worker JSON: {e}")))?;
    if let Some(obj) = val.as_object_mut() {
        obj.insert("execution_scope".into(), serde_json::json!("request"));
        obj.insert("persistent_store_modified".into(), serde_json::json!(false));
        obj.insert("analysis_complete".into(), serde_json::json!(true));
        if stamp_complete_true {
            obj.insert("complete".into(), serde_json::json!(true));
        }
        obj.insert(
            "completeness_scope".into(),
            serde_json::json!(scope.completeness_scope),
        );
        let mut scope_obj = serde_json::Map::new();
        scope_obj.insert("kind".into(), serde_json::json!(scope.kind));
        scope_obj.insert("global_verdict".into(), serde_json::json!(false));
        scope_obj.insert("selected_rows".into(), serde_json::json!(scope.selected_rows));
        scope_obj.insert(
            "snapshot_semantics".into(),
            serde_json::json!(scope.snapshot_semantics),
        );
        if let Some(iri) = scope.graph_iri {
            scope_obj.insert("graph_iri".into(), serde_json::json!(iri));
        }
        obj.insert(
            "analysis_scope".into(),
            serde_json::Value::Object(scope_obj),
        );
        obj.insert("max_seconds".into(), serde_json::json!(max_seconds));
    }
    Ok(val.to_string())
}

/// Entrypoint for `--internal-analysis-worker`.
pub fn run_worker_stdio() -> anyhow::Result<()> {
    let mut buf = Vec::new();
    io::stdin()
        .lock()
        .take((MAX_IPC_INPUT_BYTES + 1) as u64)
        .read_to_end(&mut buf)?;
    let req: WorkerRequest = serde_json::from_slice(&buf)?;
    let resp = match execute_in_process(req.op, req.nt_payload) {
        Ok(payload) => WorkerResponse {
            ok: true,
            payload: Some(payload),
            error: None,
        },
        Err(error) => WorkerResponse {
            ok: false,
            payload: None,
            error: Some(error),
        },
    };
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, &resp)?;
    out.write_all(b"\n")?;
    out.flush()?;
    Ok(())
}
