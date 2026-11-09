// Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
// SPDX-License-Identifier: MIT

//! Bounded process supervision for MCP co-evolution validation.

use super::{IncrementalReport, no_shapes, shapes_empty, validate_snapshot};
use crate::config::ReasonerConfig;
use crate::graph::GraphStore;
use crate::inputs::OntoCoevolveIncrementalInput;
use crate::runtime;
use oxigraph::model::{BlankNode, NamedNode, NamedOrBlankNode};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::io::{self, Read, Write};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::Semaphore;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

pub const WORKER_ARG: &str = "--internal-coevolve-worker";
const SHAPES_BYTES: usize = 1 << 20;
const SNAPSHOT_BYTES: usize = 32 << 20;
const SNAPSHOT_QUADS: usize = 200_000;
const IPC_INPUT_BYTES: usize = 96 << 20;
const RESULT_BYTES: usize = 2 << 20;
const DEADLINE: Duration = Duration::from_secs(20);
static SLOT: Semaphore = Semaphore::const_new(1);

#[derive(Clone, Copy, Debug)]
struct Stop {
    code: &'static str,
    message: &'static str,
}

impl fmt::Display for Stop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message)
    }
}

impl std::error::Error for Stop {}

const TIMED_OUT: Stop = Stop {
    code: "coevolve_deadline_exceeded",
    message: "Co-evolution reached the 20-second deadline. No complete verdict is available.",
};
const CANCELLED: Stop = Stop {
    code: "coevolve_cancelled",
    message: "Co-evolution was cancelled. No complete verdict is available.",
};

fn limit(message: &'static str) -> Stop {
    Stop {
        code: "coevolve_limit_exceeded",
        message,
    }
}

fn stopped(deadline: Instant, cancel: &CancellationToken) -> anyhow::Result<()> {
    if Instant::now() >= deadline {
        return Err(TIMED_OUT.into());
    }
    if cancel.is_cancelled() {
        return Err(CANCELLED.into());
    }
    Ok(())
}

fn failure(changed: usize, error: anyhow::Error) -> IncrementalReport {
    let code = error
        .downcast_ref::<Stop>()
        .map_or("coevolve_failed", |stop| stop.code);
    IncrementalReport::failed(changed, code, error.to_string())
}

struct BoundedBytes {
    bytes: Vec<u8>,
    limit: usize,
}

impl BoundedBytes {
    fn new(limit: usize) -> Self {
        Self {
            bytes: Vec::new(),
            limit,
        }
    }
}

impl Write for BoundedBytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit - self.bytes.len() {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Deserialize, Serialize)]
enum GraphName {
    Iri(String),
    Blank(String),
}

#[derive(Deserialize, Serialize)]
struct Snapshot {
    nquads: String,
    names: Vec<GraphName>,
}

impl Snapshot {
    fn capture(
        graph: &GraphStore,
        deadline: Instant,
        cancel: &CancellationToken,
    ) -> anyhow::Result<(Self, usize)> {
        graph.with_read_transaction(|transaction| {
            let mut nquads = BoundedBytes::new(SNAPSHOT_BYTES);
            let mut quads = 0;
            for quad in transaction.iter() {
                stopped(deadline, cancel)?;
                if quads == SNAPSHOT_QUADS {
                    return Err(limit("The co-evolution snapshot exceeds 200,000 quads.").into());
                }
                writeln!(&mut nquads, "{} .", quad?)
                    .map_err(|_| limit("The co-evolution snapshot exceeds 32 MiB."))?;
                quads += 1;
            }
            let mut remaining = SNAPSHOT_BYTES - nquads.bytes.len();
            let mut names = Vec::new();
            for name in transaction.named_graphs() {
                stopped(deadline, cancel)?;
                let name = name?;
                let label = match &name {
                    NamedOrBlankNode::NamedNode(iri) => iri.as_str(),
                    NamedOrBlankNode::BlankNode(node) => node.as_str(),
                };
                // Account for the graph-name record as well as the RDF bytes.
                remaining = remaining
                    .checked_sub(label.len() + 16)
                    .ok_or_else(|| limit("The co-evolution snapshot exceeds 32 MiB."))?;
                names.push(match name {
                    NamedOrBlankNode::NamedNode(iri) => GraphName::Iri(iri.as_str().to_owned()),
                    NamedOrBlankNode::BlankNode(node) => GraphName::Blank(node.as_str().to_owned()),
                });
            }
            Ok((
                Self {
                    nquads: String::from_utf8(nquads.bytes)?,
                    names,
                },
                quads,
            ))
        })
    }

    fn restore(self) -> anyhow::Result<Arc<GraphStore>> {
        let names = self
            .names
            .into_iter()
            .map(|name| match name {
                GraphName::Iri(iri) => Ok(NamedOrBlankNode::from(NamedNode::new(iri)?)),
                GraphName::Blank(id) => Ok(NamedOrBlankNode::from(BlankNode::new(id)?)),
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        GraphStore::from_snapshot(&self.nquads, names)
    }
}

#[derive(Deserialize, Serialize)]
struct Request {
    snapshot: Snapshot,
    shapes_ttl: String,
    changed_iris: Vec<String>,
    profile: String,
    reasoner: ReasonerConfig,
    tableaux_max_steps: usize,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Stage {
    Snapshot,
    WorkerSetup,
    Reasoning,
    Shacl,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "event", content = "value", rename_all = "snake_case")]
enum Event {
    Phase(Stage),
    Result(IncrementalReport),
}

struct Timing {
    stage: Stage,
    since: Instant,
    snapshot_ms: u128,
    reasoning_ms: Option<u128>,
    shacl_ms: Option<u128>,
    quads: usize,
    worker_reaped: Option<bool>,
}

impl Timing {
    fn new() -> Self {
        Self {
            stage: Stage::Snapshot,
            since: Instant::now(),
            snapshot_ms: 0,
            reasoning_ms: None,
            shacl_ms: None,
            quads: 0,
            worker_reaped: None,
        }
    }

    fn record_stage(&mut self) {
        let millis = self.since.elapsed().as_millis();
        match self.stage {
            Stage::Snapshot => self.snapshot_ms = millis,
            Stage::Reasoning => self.reasoning_ms = Some(millis),
            Stage::Shacl => self.shacl_ms = Some(millis),
            Stage::WorkerSetup => {}
        }
    }

    fn advance(&mut self, stage: Stage) {
        self.record_stage();
        self.stage = stage;
        self.since = Instant::now();
    }

    fn log(mut self, report: &IncrementalReport) {
        self.record_stage();
        let outcome = report.error_code.as_deref().unwrap_or(if report.complete {
            "complete"
        } else {
            "undetermined"
        });
        eprintln!(
            "{}",
            serde_json::json!({
                "event": "coevolve_validation",
                "version": crate::BUILD_VERSION,
                "outcome": outcome,
                "stage": self.stage,
                "quads": self.quads,
                "snapshot_ms": self.snapshot_ms,
                "reasoning_ms": self.reasoning_ms,
                "shacl_ms": self.shacl_ms,
                "worker_reaped": self.worker_reaped,
            })
        );
    }
}

enum Prepared {
    Empty(IncrementalReport),
    Worker { request: Vec<u8>, quads: usize },
}

fn prepare(
    graph: &Arc<GraphStore>,
    input: OntoCoevolveIncrementalInput,
    deadline: Instant,
    cancel: &CancellationToken,
) -> anyhow::Result<Prepared> {
    stopped(deadline, cancel)?;
    if input.shapes_ttl.len() > SHAPES_BYTES {
        return Err(limit("The shapes document exceeds 1 MiB.").into());
    }
    if shapes_empty(&input.shapes_ttl)? {
        return Ok(Prepared::Empty(no_shapes(graph, input.changed_iris.len())?));
    }
    let (snapshot, quads) = Snapshot::capture(graph, deadline, cancel)?;
    let mut frame = BoundedBytes::new(IPC_INPUT_BYTES);
    serde_json::to_writer(
        &mut frame,
        &Request {
            snapshot,
            shapes_ttl: input.shapes_ttl,
            changed_iris: input.changed_iris,
            profile: input.profile.unwrap_or_else(|| "owl-rl".to_owned()),
            reasoner: ReasonerConfig {
                tableaux_max_depth: runtime::tableaux_max_depth(),
                tableaux_max_nodes: runtime::tableaux_max_nodes(),
                max_iterations: runtime::reasoner_max_iterations(),
                tableaux_test_timeout_ms: runtime::tableaux_test_timeout_ms().unwrap_or(0) as usize,
                classify_timeout_ms: runtime::classify_timeout_ms().unwrap_or(0) as usize,
            },
            tableaux_max_steps: runtime::tableaux_max_steps().unwrap_or(0) as usize,
        },
    )
    .map_err(|_| limit("The co-evolution worker input exceeds its encoded size limit."))?;
    stopped(deadline, cancel)?;
    Ok(Prepared::Worker {
        request: frame.bytes,
        quads,
    })
}

#[cfg(target_os = "linux")]
fn bound_process(command: &mut Command) {
    const MEMORY: libc::rlim_t = 1 << 30;
    // Only async-signal-safe syscalls run between fork and exec. The parent
    // death signal also covers a service that exits before async cleanup.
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

async fn exchange(
    child: &mut Child,
    request: Vec<u8>,
    timing: &mut Timing,
) -> anyhow::Result<IncrementalReport> {
    let mut input = child.stdin.take().expect("worker stdin is piped");
    input.write_all(&request).await?;
    drop(input);
    drop(request);

    let output = child.stdout.take().expect("worker stdout is piped");
    let mut output = BufReader::new(output.take((RESULT_BYTES + 1024) as u64));
    let mut frame = Vec::new();
    let report = loop {
        frame.clear();
        if output.read_until(b'\n', &mut frame).await? == 0 {
            anyhow::bail!("The co-evolution worker exited before returning a verdict.");
        }
        match serde_json::from_slice::<Event>(&frame)? {
            Event::Phase(stage) => timing.advance(stage),
            Event::Result(report) => break report,
        }
    };
    let status = child.wait().await?;
    timing.worker_reaped = Some(true);
    anyhow::ensure!(
        status.success(),
        "The co-evolution worker failed before completing."
    );
    Ok(report)
}

async fn run(
    graph: Arc<GraphStore>,
    input: OntoCoevolveIncrementalInput,
    deadline: Instant,
    cancel: CancellationToken,
    timing: &mut Timing,
) -> anyhow::Result<IncrementalReport> {
    let capture_cancel = cancel.clone();
    let prepared =
        tokio::task::spawn_blocking(move || prepare(&graph, input, deadline, &capture_cancel))
            .await??;
    stopped(deadline, &cancel)?;
    let (request, quads) = match prepared {
        Prepared::Empty(report) => return Ok(report),
        Prepared::Worker { request, quads } => (request, quads),
    };
    timing.quads = quads;
    timing.advance(Stage::WorkerSetup);
    let mut command = Command::new(std::env::current_exe()?);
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
    let mut child = command.spawn()?;
    timing.worker_reaped = Some(false);
    let result = tokio::select! {
        biased;
        _ = tokio::time::sleep_until(deadline) => Err(TIMED_OUT.into()),
        _ = cancel.cancelled() => Err(CANCELLED.into()),
        result = exchange(&mut child, request, timing) => result,
    };
    if timing.worker_reaped == Some(false) {
        let _ = child.start_kill();
        child.wait().await?;
        timing.worker_reaped = Some(true);
    }
    result
}

pub(crate) async fn bounded_incremental_check(
    graph: Arc<GraphStore>,
    input: OntoCoevolveIncrementalInput,
    caller: CancellationToken,
) -> IncrementalReport {
    let changed = input.changed_iris.len();
    let deadline = Instant::now() + DEADLINE;
    let Ok(permit) = SLOT.try_acquire() else {
        let report = IncrementalReport::failed(
            changed,
            "coevolve_busy",
            "A co-evolution validation is already running.",
        );
        Timing::new().log(&report);
        return report;
    };
    let cancel = caller.child_token();
    let _cancel_when_abandoned = cancel.clone().drop_guard();
    let job = tokio::spawn(async move {
        let _permit = permit;
        let mut timing = Timing::new();
        let report = run(graph, input, deadline, cancel, &mut timing)
            .await
            .unwrap_or_else(|error| failure(changed, error));
        timing.log(&report);
        report
    });
    // The supervisor keeps the slot until capture has stopped and any child
    // has been reaped, even if this response times out or the caller leaves.
    match tokio::time::timeout_at(deadline, job).await {
        Ok(Ok(report)) => report,
        Ok(Err(error)) => failure(changed, error.into()),
        Err(_) => failure(changed, TIMED_OUT.into()),
    }
}

/// The hidden worker reads its only input from the parent and opens a fresh
/// memory store. It does not start the ordinary CLI or daemon configuration.
pub fn run_worker_stdio() -> anyhow::Result<()> {
    let request: Request =
        serde_json::from_reader(io::stdin().lock().take(IPC_INPUT_BYTES as u64 + 1))?;
    let mut output = io::stdout().lock();
    let changed = request.changed_iris.len();
    runtime::apply_reasoner(&request.reasoner);
    runtime::set_tableaux_max_steps(request.tableaux_max_steps);
    let report = request
        .snapshot
        .restore()
        .and_then(|graph| {
            validate_snapshot(
                &graph,
                &request.shapes_ttl,
                &request.changed_iris,
                &request.profile,
                |stage| {
                    serde_json::to_writer(&mut output, &Event::Phase(stage))?;
                    output.write_all(b"\n")?;
                    output.flush()?;
                    Ok(())
                },
            )
        })
        .unwrap_or_else(|error| failure(changed, error));

    let mut result = BoundedBytes::new(RESULT_BYTES);
    if serde_json::to_writer(&mut result, &Event::Result(report)).is_err() {
        let report = failure(
            changed,
            limit("The co-evolution result exceeds 2 MiB.").into(),
        );
        serde_json::to_writer(&mut output, &Event::Result(report))?;
    } else {
        output.write_all(&result.bytes)?;
    }
    output.write_all(b"\n")?;
    output.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_snapshot_retains_quad_identity_and_empty_named_graphs() {
        let source = GraphStore::from_snapshot(
            "_:n <urn:p> <urn:o> .\n_:n <urn:q> <urn:r> <urn:g> .\n_:n <urn:p> <urn:o> _:b .",
            [
                NamedNode::new("urn:empty").unwrap().into(),
                BlankNode::new("empty").unwrap().into(),
            ],
        )
        .unwrap();
        let (snapshot, quads) = Snapshot::capture(
            &source,
            Instant::now() + DEADLINE,
            &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(quads, 3);
        let restored = snapshot.restore().unwrap();
        let quads = |graph: &GraphStore| {
            let mut quads = graph.all_quads().unwrap();
            quads.sort();
            quads
        };
        let names = |graph: &GraphStore| {
            graph
                .with_read_transaction(|tx| {
                    let mut names = tx.named_graphs().collect::<Result<Vec<_>, _>>()?;
                    names.sort_by_key(ToString::to_string);
                    Ok(names)
                })
                .unwrap()
        };
        assert_eq!(quads(&source), quads(&restored));
        assert_eq!(names(&source), names(&restored));
        assert_eq!(names(&restored).len(), 4);
    }
}
