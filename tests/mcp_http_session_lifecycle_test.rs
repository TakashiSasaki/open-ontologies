// SPDX-FileCopyrightText: 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
// SPDX-License-Identifier: MIT
// Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)

//! Exercise the compiled serve-http entry point, not a mocked transport.

use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const VERSION: &str = "2025-11-25";

struct HttpServer {
    child: Child,
    dir: tempfile::TempDir,
    client: Client,
    url: String,
}

impl Drop for HttpServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl HttpServer {
    async fn start(http_options: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        std::fs::write(
            &config,
            format!(
                "[storage]\nmode = 'memory'\n\
                 [cache]\ndir = {:?}\nidle_ttl_secs = 0\n\
                 [embeddings]\nmodel_path = {:?}\ntokenizer_path = {:?}\n\
                 [http]\n{http_options}\n",
                dir.path().join("cache"),
                dir.path().join("absent.onnx"),
                dir.path().join("absent-tokenizer.json"),
            ),
        )
        .unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let log = std::fs::File::create(dir.path().join("server.log")).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_open-ontologies"))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", dir.path())
            .env("TMPDIR", std::env::temp_dir())
            .env("TOKIO_WORKER_THREADS", "2")
            .args(["--no-connect", "--data-dir"])
            .arg(dir.path().join("state"))
            .args(["serve-http", "--config"])
            .arg(config)
            .args(["--host", "127.0.0.1", "--port", &addr.port().to_string()])
            .stdout(Stdio::from(log.try_clone().unwrap()))
            .stderr(Stdio::from(log))
            .spawn()
            .unwrap();
        let mut server = Self {
            child,
            dir,
            client: Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(10))
                .build()
                .unwrap(),
            url: format!("http://{addr}"),
        };
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            assert!(
                server.child.try_wait().unwrap().is_none(),
                "HTTP server exited: {}",
                server.log()
            );
            if server
                .client
                .get(format!("{}/health", server.url))
                .send()
                .await
                .is_ok()
            {
                return server;
            }
            assert!(
                Instant::now() < deadline,
                "HTTP server did not bind: {}",
                server.log()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("server.log")).unwrap()
    }

    fn source(&self) -> String {
        let path = self.dir.path().join("loaded.ttl");
        std::fs::write(&path, "<urn:http-test> <urn:p> <urn:o> .").unwrap();
        path.to_string_lossy().into_owned()
    }

    async fn rpc(
        &self,
        payload: Value,
        session: Option<&str>,
        version: &str,
    ) -> (StatusCode, Option<String>, Value) {
        let mut request = self
            .client
            .post(format!("{}/mcp", self.url))
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", version)
            .header("Mcp-Method", payload["method"].as_str().unwrap())
            .json(&payload);
        if let Some(session) = session {
            request = request.header("Mcp-Session-Id", session);
        }
        let response = request.send().await.unwrap();
        let status = response.status();
        let session = response
            .headers()
            .get("Mcp-Session-Id")
            .map(|s| s.to_str().unwrap().to_string());
        let text = response.text().await.unwrap();
        let body = text
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .filter_map(|data| serde_json::from_str::<Value>(data.trim()).ok())
            .next_back()
            .unwrap_or_else(|| {
                if text.is_empty() {
                    Value::Null
                } else {
                    serde_json::from_str(&text).unwrap_or_else(|_| json!({"http_body": text}))
                }
            });
        (status, session, body)
    }

    async fn initialize(&self) -> String {
        let (status, session, response) = self
            .rpc(
                json!({
                    "jsonrpc": "2.0", "id": 10, "method": "initialize", "params": {
                        "protocolVersion": VERSION, "capabilities": {},
                        "clientInfo": {"name": "session-lifecycle-test", "version": "1"}
                    }
                }),
                None,
                VERSION,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{response}");
        assert_eq!(response["result"]["protocolVersion"], VERSION, "{response}");
        assert_eq!(
            response["result"]["serverInfo"]["version"],
            open_ontologies::BUILD_VERSION
        );
        let session = session.expect("initialize must establish a session");
        let (status, _, response) = self
            .rpc(
                json!({
                    "jsonrpc": "2.0", "method": "notifications/initialized"
                }),
                Some(&session),
                VERSION,
            )
            .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{response}");
        session
    }

    async fn call(&self, session: &str, name: &str, arguments: Value) -> Value {
        let (status, _, response) = self
            .rpc(
                json!({
                    "jsonrpc": "2.0", "id": 20, "method": "tools/call",
                    "params": {"name": name, "arguments": arguments}
                }),
                Some(session),
                VERSION,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{response}");
        tool_body(&response)
    }
}

fn tool_body(response: &Value) -> Value {
    assert!(response.get("result").is_some(), "{response}");
    assert_ne!(response["result"]["isError"], true, "{response}");
    serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

fn inline_call(id: u64, name: &str, arguments: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {
        "name": name, "arguments": arguments,
        "_meta": {
            "io.modelcontextprotocol/protocolVersion": VERSION,
            "io.modelcontextprotocol/clientCapabilities": {}
        }
    }})
}

#[tokio::test]
async fn stateful_http_rejects_inline_tool_lifecycle_even_for_a_supported_old_revision() {
    let server = HttpServer::start("").await;
    let (_, _, load) = server
        .rpc(
            inline_call(1, "onto_load", json!({"path": server.source()})),
            None,
            VERSION,
        )
        .await;
    let (_, _, status) = server
        .rpc(
            inline_call(2, "onto_cache_status", json!({})),
            None,
            VERSION,
        )
        .await;
    let (_, _, unload) = server
        .rpc(
            inline_call(3, "onto_unload", json!({"delete_cache": true})),
            None,
            VERSION,
        )
        .await;
    assert_eq!(
        load["error"]["code"], -32600,
        "stateful HTTP must reject before tool dispatch; load={load}; status={status}; unload={unload}"
    );
    assert_eq!(status["error"]["code"], -32600, "{status}");
    assert_eq!(unload["error"]["code"], -32600, "{unload}");
    let stats: Value = server
        .client
        .get(format!("{}/api/stats", server.url))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        stats["triples"], 0,
        "a rejected load must not mutate the graph: {stats}"
    );
}

#[tokio::test]
async fn initialized_http_sessions_retain_registry_and_lineage_across_requests() {
    let server = HttpServer::start("").await;
    let a = server.initialize().await;
    let b = server.initialize().await;
    assert_ne!(a, b);
    let loaded = server
        .call(&a, "onto_load", json!({"path": server.source()}))
        .await;
    assert_eq!(loaded["ok"], true, "{loaded}");
    let cache_path = loaded["cache_path"].as_str().unwrap();
    assert!(std::path::Path::new(cache_path).exists());
    let status = server.call(&a, "onto_cache_status", json!({})).await;
    assert_eq!(status["active"]["name"], "loaded", "{status}");
    let other = server.call(&b, "onto_cache_status", json!({})).await;
    assert!(
        other["active"].is_null(),
        "active slot is session-local: {other}"
    );
    assert_eq!(
        server.call(&b, "onto_status", json!({})).await["triples_loaded"],
        1
    );

    let lineage = server.call(&a, "onto_lineage", json!({})).await;
    assert!(lineage["session_id"].is_string(), "{lineage}");
    assert_eq!(
        server.call(&a, "onto_lineage", json!({})).await["session_id"],
        lineage["session_id"]
    );
    assert_ne!(
        server.call(&b, "onto_lineage", json!({})).await["session_id"],
        lineage["session_id"]
    );

    // A genuine session header must not bless the fresh handler selected by
    // inline metadata. Rejection must also leave the original session intact.
    let (_, _, rejected) = server
        .rpc(
            inline_call(30, "onto_unload", json!({"delete_cache": true})),
            Some(&a),
            VERSION,
        )
        .await;
    assert_eq!(rejected["error"]["code"], -32600, "{rejected}");
    assert_eq!(
        server.call(&a, "onto_cache_status", json!({})).await["active"]["name"],
        "loaded"
    );

    // Older session clients may supply protocol metadata without selecting
    // the complete inline lifecycle. Do not ban _meta indiscriminately.
    let (_, _, partial_meta) = server
        .rpc(
            json!({
                "jsonrpc": "2.0", "id": 31, "method": "tools/call", "params": {
                    "name": "onto_cache_status", "arguments": {}, "_meta": {
                        "io.modelcontextprotocol/protocolVersion": VERSION
                    }
                }
            }),
            Some(&a),
            VERSION,
        )
        .await;
    assert_eq!(tool_body(&partial_meta)["active"]["name"], "loaded");

    let unloaded = server
        .call(&a, "onto_unload", json!({"delete_cache": true}))
        .await;
    assert_eq!(unloaded["unloaded"], "loaded", "{unloaded}");
    assert!(!std::path::Path::new(cache_path).exists());
    assert!(server.call(&a, "onto_cache_status", json!({})).await["active"].is_null());
    assert_eq!(
        server.call(&b, "onto_status", json!({})).await["triples_loaded"],
        0
    );
}

#[tokio::test]
async fn unsupported_http_discovery_lists_session_versions_and_allows_initialize_fallback() {
    let server = HttpServer::start("").await;
    let (_, session, response) = server
        .rpc(
            json!({
                "jsonrpc": "2.0", "id": 40, "method": "server/discover", "params": {"_meta": {
                    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                    "io.modelcontextprotocol/clientCapabilities": {}
                }}
            }),
            None,
            "2026-07-28",
        )
        .await;
    assert!(session.is_none());
    assert_eq!(response["error"]["code"], -32022, "{response}");
    assert_eq!(
        response["error"]["data"]["supported"],
        json!(["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"])
    );
    let session = server.initialize().await;
    assert_eq!(
        server.call(&session, "onto_status", json!({})).await["status"],
        "ok"
    );
}

#[tokio::test]
async fn explicit_stateless_http_keeps_request_local_state_without_claiming_a_session() {
    let server = HttpServer::start("stateful_mode = false").await;
    let (_, session, load) = server
        .rpc(
            inline_call(50, "onto_load", json!({"path": server.source()})),
            None,
            VERSION,
        )
        .await;
    assert!(session.is_none());
    assert_eq!(tool_body(&load)["ok"], true);
    let (_, _, status) = server
        .rpc(
            inline_call(51, "onto_cache_status", json!({})),
            None,
            VERSION,
        )
        .await;
    assert!(tool_body(&status)["active"].is_null());
    let (_, _, first) = server
        .rpc(inline_call(52, "onto_lineage", json!({})), None, VERSION)
        .await;
    let (_, _, second) = server
        .rpc(inline_call(53, "onto_lineage", json!({})), None, VERSION)
        .await;
    let first = tool_body(&first);
    let second = tool_body(&second);
    assert!(first["session_id"].is_string());
    assert_ne!(first["session_id"], second["session_id"]);
    assert!(server.log().contains(
        "stateful_mode=false: active-ontology, lineage and embedding state are request-local"
    ));
}

#[tokio::test]
async fn http_lifecycle_guard_preserves_host_and_bounded_body_enforcement() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    for (options, limit) in [
        ("", 4 * 1024 * 1024),
        ("max_request_body_bytes = 1024", 1024),
    ] {
        let server = HttpServer::start(options).await;
        let request = inline_call(60, "onto_status", json!({}));
        let hostile = server
            .client
            .post(format!("{}/mcp", server.url))
            .header("Host", "untrusted.example")
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", VERSION)
            .json(&request)
            .send()
            .await
            .unwrap();
        assert_eq!(hostile.status(), StatusCode::FORBIDDEN);

        let mut oversized = request;
        oversized["params"]["_meta"]["padding"] = json!("x".repeat(limit));
        let oversized = serde_json::to_string(&oversized).unwrap();
        let response = server
            .client
            .post(format!("{}/mcp", server.url))
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", VERSION)
            .header("Content-Type", "application/json")
            .body(oversized.clone())
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);

        // No Content-Length: the actual streamed body must also stay bounded.
        let addr = server.url.strip_prefix("http://").unwrap();
        let mut socket = tokio::net::TcpStream::connect(addr).await.unwrap();
        let chunked = format!(
            "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAccept: application/json, text/event-stream\r\nContent-Type: application/json\r\nMCP-Protocol-Version: {VERSION}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{oversized}\r\n0\r\n\r\n",
            oversized.len()
        );
        socket.write_all(chunked.as_bytes()).await.unwrap();
        let mut response = Vec::new();
        tokio::time::timeout(Duration::from_secs(10), socket.read_to_end(&mut response))
            .await
            .unwrap()
            .unwrap();
        let response = String::from_utf8_lossy(&response);
        assert!(response.starts_with("HTTP/1.1 413"), "{response}");

        // Valid bounded initialize/session traffic still works with this limit.
        let session = server.initialize().await;
        assert_eq!(
            server.call(&session, "onto_status", json!({})).await["status"],
            "ok"
        );
    }
}
