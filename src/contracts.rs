// SPDX-FileCopyrightText: 2026 Fabio Rovai
// SPDX-License-Identifier: MIT
// Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)

//! Opt-in versioned public data contract registry (`onto_contract_*`).
//!
//! Enabled only when `--contracts-origin` / `OPEN_ONTOLOGIES_CONTRACTS_ORIGIN`
//! / `[mcp] contracts_origin` is configured with a valid HTTPS origin.
//! Stores catalog metadata in `<origin/contracts#catalog>` and per-part RDF
//! documents in `<entry#graph-part>` named graphs using the
//! `co: <urn:open-ontologies:contracts:v1:>` vocabulary.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use oxigraph::model::{NamedOrBlankNode, Term};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::graph::GraphStore;
use crate::server::OpenOntologiesServer;

const CONTRACT_LIMIT: usize = 384 * 1024;
const CONTRACT_ROWS: usize = 3000;
const CONTRACT_PAGE: usize = 25;
const CONTRACT_PREFIXES: &str = "PREFIX co: <urn:open-ontologies:contracts:v1:>\n";

const CONTRACT_ENTRY_FIELDS: &str = r#"
?entry co:id ?id ; co:edition ?edition ; co:status ?status ; co:revision ?revision ;
  co:title ?title ; co:description ?description ; co:updated ?updated .
OPTIONAL { ?entry co:source ?source }
OPTIONAL { ?entry co:derivedFromRevision ?derived }
"#;

const CONTRACT_ENTRY_SELECT: &str = "SELECT ?entry ?id ?edition ?status ?revision ?title ?description ?updated ?source ?derived WHERE { ";

const PUBLIC_DECLARATIONS: &str = r#"?s a ?type . VALUES (?type ?kind) {
  (<http://www.w3.org/2002/07/owl#Class> "class")
  (<http://www.w3.org/2000/01/rdf-schema#Class> "class")
  (<http://www.w3.org/1999/02/22-rdf-syntax-ns#Property> "property")
  (<http://www.w3.org/2002/07/owl#ObjectProperty> "property")
  (<http://www.w3.org/2002/07/owl#DatatypeProperty> "property")
  (<http://www.w3.org/2002/07/owl#AnnotationProperty> "property")
} FILTER(isIRI(?s)) "#;

const CONTRACT_TERM_VALUES: &str = r#"
  OPTIONAL {
    ?s ?lp ?lv . VALUES ?lp { <http://www.w3.org/2000/01/rdf-schema#label>
     <http://www.w3.org/2004/02/skos/core#prefLabel> <http://purl.org/dc/terms/title> <http://purl.org/dc/elements/1.1/title> }
    FILTER(isLiteral(?lv))
    BIND(CONCAT(IF(LANGMATCHES(LANG(?lv),"ja"),"0",IF(LANGMATCHES(LANG(?lv),"en"),"1","2")),SUBSTR(STR(?lv),1,240)) AS ?labelValue)
  }
  OPTIONAL {
    ?s ?dp ?dv . VALUES ?dp { <http://www.w3.org/2000/01/rdf-schema#comment>
     <http://www.w3.org/2004/02/skos/core#definition> <http://purl.org/dc/terms/description> }
    FILTER(isLiteral(?dv))
    BIND(CONCAT(IF(LANGMATCHES(LANG(?dv),"ja"),"0",IF(LANGMATCHES(LANG(?dv),"en"),"1","2")),SUBSTR(STR(?dv),1,2000)) AS ?descriptionValue)
  }
  OPTIONAL { ?s <http://www.w3.org/2000/01/rdf-schema#isDefinedBy> ?defined . FILTER(isIRI(?defined)) }
"#;

// ── Validators ────────────────────────────────────────────────────────────────

fn is_contract_slug(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() || b.len() > 63 || !b[0].is_ascii_lowercase() {
        return false;
    }
    b[1..]
        .iter()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

fn is_contract_version(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() || b.len() > 63 || !b[0].is_ascii_digit() {
        return false;
    }
    b[1..]
        .iter()
        .all(|c| c.is_ascii_alphanumeric() || *c == b'.' || *c == b'-')
}

fn is_contract_request_id(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() || b.len() > 64 || !b[0].is_ascii_alphanumeric() {
        return false;
    }
    b[1..]
        .iter()
        .all(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'-')
}

fn is_contract_revision(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn is_valid_contract_part(part: &str) -> bool {
    part == "ontology"
        || part == "shapes"
        || part
            .strip_prefix("example-")
            .is_some_and(is_contract_slug)
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn new_contract_revision() -> String {
    let mut buf = [0u8; 16];
    #[cfg(unix)]
    {
        use std::io::Read as _;
        if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
            if f.read_exact(&mut buf).is_ok() {
                return hex_encode(&buf);
            }
        }
    }
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut h = Sha256::new();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    h.update(now.to_le_bytes());
    h.update(std::process::id().to_le_bytes());
    h.update(
        COUNTER
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .to_le_bytes(),
    );
    let digest = h.finalize();
    buf.copy_from_slice(&digest[..16]);
    hex_encode(&buf)
}

fn utc_now_rfc3339_nanos() -> String {
    chrono::Utc::now()
        .format("%Y-%m-%dT%H:%M:%S.%9fZ")
        .to_string()
}

fn rdf_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

fn bare_iri(term: &str) -> String {
    let t = term.trim();
    if t.starts_with('<') && t.ends_with('>') && t.len() >= 2 {
        t[1..t.len() - 1].to_string()
    } else {
        t.to_string()
    }
}

fn unescape_rdf_literal(raw: &str) -> String {
    let t = raw.trim();
    if t.is_empty() {
        return String::new();
    }
    if let Ok(s) = serde_json::from_str::<String>(t) {
        return s;
    }
    if let Some(rest) = t.strip_prefix('"') {
        let mut escaped = false;
        for (idx, ch) in rest.char_indices() {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
                continue;
            }
            if ch == '"' {
                let quoted = &t[..idx + 2];
                if let Ok(s) = serde_json::from_str::<String>(quoted) {
                    return s;
                }
                break;
            }
        }
    }
    t.to_string()
}

fn contract_text(row: &BTreeMap<String, String>, key: &str) -> String {
    row.get(key)
        .map(|v| unescape_rdf_literal(v))
        .unwrap_or_default()
}

fn url_encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

// ── Errors & Data Models ──────────────────────────────────────────────────────

#[derive(Debug)]
struct ContractFault {
    code: &'static str,
    message: String,
    current_revision: Option<String>,
    request_id: Option<String>,
}

impl ContractFault {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            current_revision: None,
            request_id: None,
        }
    }

    fn with_current_revision(mut self, rev: impl Into<String>) -> Self {
        self.current_revision = Some(rev.into());
        self
    }

    fn with_request_id(mut self, id: impl Into<String>) -> Self {
        self.request_id = Some(id.into());
        self
    }

    fn to_json_string(&self) -> String {
        let mut obj = serde_json::Map::new();
        obj.insert("error".into(), serde_json::json!(self.message));
        obj.insert("error_code".into(), serde_json::json!(self.code));
        if let Some(ref rev) = self.current_revision {
            obj.insert("current_revision".into(), serde_json::json!(rev));
        }
        if let Some(ref rid) = self.request_id {
            obj.insert("request_id".into(), serde_json::json!(rid));
        }
        serde_json::Value::Object(obj).to_string()
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ContractRef {
    /// Contract slug.
    pub contract: String,
    /// `draft` or a specific release version.
    #[serde(default)]
    pub edition: Option<String>,
    /// Optional expected revision.
    #[serde(default)]
    pub revision: Option<String>,
}

impl JsonSchema for ContractRef {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ContractRef".into()
    }

    fn json_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "object",
            "additionalProperties": false,
            "required": ["contract", "edition"],
            "properties": {
                "contract": {
                    "type": "string",
                    "description": "Contract slug."
                },
                "edition": {
                    "type": "string",
                    "description": "draft or a specific release version."
                },
                "revision": {
                    "type": ["string", "null"],
                    "description": "Optional expected revision."
                }
            }
        })
    }
}

impl ContractRef {
    fn validate(&self) -> Result<(), ContractFault> {
        if !is_contract_slug(&self.contract) {
            return Err(ContractFault::new(
                "invalid_arguments",
                "contract must be a lowercase slug starting with a letter",
            ));
        }
        if let Some(ed) = self.edition.as_deref().filter(|s| !s.is_empty()) {
            if ed != "draft" && !is_contract_version(ed) {
                return Err(ContractFault::new(
                    "invalid_arguments",
                    "edition must be draft or a version starting with a digit",
                ));
            }
        }
        if let Some(rev) = self.revision.as_deref().filter(|s| !s.is_empty()) {
            if !is_contract_revision(rev) {
                return Err(ContractFault::new("invalid_arguments", "invalid revision"));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContractSaveDraftInput {
    /// Lowercase contract slug.
    pub contract: String,
    /// Unique request ID for this edition.
    pub request_id: String,
    /// Current draft revision for replacement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<String>,
    /// Display title.
    pub title: String,
    /// Purpose and definitions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Optional source IRI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_iri: Option<String>,
    /// Inline Turtle vocabulary.
    pub ontology_turtle: String,
    /// Optional inline SHACL Turtle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shapes_turtle: Option<String>,
    /// Named synthetic examples as inline Turtle. Keys are lowercase slugs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub examples: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContractPublishInput {
    /// Contract slug.
    pub contract: String,
    /// Version starting with a digit, e.g. 1.0.
    pub version: String,
    /// Exact draft revision to release.
    pub expected_revision: String,
    /// Unique request ID for this edition.
    pub request_id: String,
}

#[derive(Debug, Clone, Deserialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct ContractSearchInput {
    /// Name, definition or IRI. Required when kind is term.
    #[serde(default)]
    pub query: Option<String>,
    /// Result kind: `all`, `contract`, or `term`.
    #[serde(default)]
    pub kind: Option<String>,
    /// Filter by status: `draft` or `released`.
    #[serde(default)]
    pub status: Option<String>,
    /// Pagination offset (0-10000).
    #[serde(default)]
    #[schemars(range(min = 0, max = 10000))]
    pub offset: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct ContractGetInput {
    /// Contract slug. Supply contract OR iri.
    #[serde(default)]
    pub contract: Option<String>,
    /// Exact contract or term IRI.
    #[serde(default)]
    pub iri: Option<String>,
    /// `draft` or a version, or omit to select the latest release and fall back to the draft.
    #[serde(default)]
    pub edition: Option<String>,
    /// Optional expected revision.
    #[serde(default)]
    pub revision: Option<String>,
    /// `ontology`, `shapes`, or `example-<name>` to retrieve Turtle.
    #[serde(default)]
    pub part: Option<String>,
    /// Look up a draft or release operation. Requires contract and edition.
    #[serde(default)]
    pub request_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContractCompareInput {
    /// Old contract edition reference.
    pub old: ContractRef,
    /// New contract edition reference.
    pub new: ContractRef,
    /// Optional named synthetic examples as inline Turtle. Keys are lowercase slugs.
    #[serde(default)]
    pub examples: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Serialize)]
struct ContractPart {
    name: String,
    url: String,
}

#[derive(Debug, Clone, Serialize)]
struct ContractEntry {
    contract: String,
    iri: String,
    edition: String,
    status: String,
    revision: String,
    title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    description: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    source_iri: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    derived_from_revision: String,
    updated_at: String,
    url: String,
    vocabulary_iri: String,
    vocabulary_url: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    parts: Vec<ContractPart>,
}

#[derive(Debug, Clone, Serialize)]
struct ContractTerm {
    iri: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    definition: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    source_iri: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    contract: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    edition: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    status: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    revision: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    contract_url: String,
}

#[derive(Debug, Clone, Serialize)]
struct ContractReceipt {
    contract: String,
    edition: String,
    status: String,
    revision: String,
    request_id: String,
    url: String,
    #[serde(skip)]
    replay: bool,
}

struct ContractOperation {
    entry: ContractEntry,
    id: String,
    digest: String,
}

impl ContractOperation {
    fn subject(&self) -> String {
        format!("<{}#operation-{}>", self.entry.url, self.id)
    }
}

struct ContractCatalog<'a> {
    origin: &'a str,
    graph: &'a Arc<GraphStore>,
}

impl<'a> ContractCatalog<'a> {
    fn catalog_iri(&self) -> String {
        format!("<{}/contracts#catalog>", self.origin)
    }

    fn contract_url(&self, id: &str) -> String {
        format!("{}/contracts/{}", self.origin, id)
    }

    fn entry_url(&self, id: &str, edition: &str) -> String {
        format!("{}/{}", self.contract_url(id), edition)
    }

    fn vocabulary_url(&self, id: &str) -> String {
        format!("{}/vocab/{}", self.origin, id)
    }

    fn part_graph(entry_url: &str, name: &str) -> String {
        format!("<{entry_url}#graph-{name}>")
    }

    fn select_rows(&self, query: &str) -> Result<Vec<BTreeMap<String, String>>, ContractFault> {
        let raw = self
            .graph
            .sparql_select(query)
            .map_err(|e| ContractFault::new("store_error", format!("cannot read the contract graph: {e}")))?;
        let val: serde_json::Value = serde_json::from_str(&raw)
            .map_err(|_| ContractFault::new("store_error", "cannot read the contract graph"))?;
        let arr = val
            .get("results")
            .and_then(|v| v.as_array())
            .ok_or_else(|| ContractFault::new("store_error", "cannot read the contract graph"))?;
        let mut out = Vec::with_capacity(arr.len());
        for item in arr {
            let mut row = BTreeMap::new();
            if let Some(map) = item.as_object() {
                for (k, v) in map {
                    if let Some(s) = v.as_str() {
                        row.insert(k.clone(), s.to_string());
                    }
                }
            }
            out.push(row);
        }
        Ok(out)
    }

    fn operation<T: Serialize>(
        &self,
        id: &str,
        edition: &str,
        request_id: &str,
        input: &T,
    ) -> ContractOperation {
        let status = if edition == "draft" {
            "draft"
        } else {
            "released"
        };
        let bytes = serde_json::to_vec(input).unwrap_or_default();
        let digest = hex_encode(&Sha256::digest(&bytes));
        ContractOperation {
            entry: ContractEntry {
                contract: id.to_string(),
                iri: self.contract_url(id),
                edition: edition.to_string(),
                status: status.to_string(),
                revision: String::new(),
                title: String::new(),
                description: String::new(),
                source_iri: String::new(),
                derived_from_revision: String::new(),
                updated_at: String::new(),
                url: self.entry_url(id, edition),
                vocabulary_iri: format!("{}#", self.vocabulary_url(id)),
                vocabulary_url: self.vocabulary_url(id),
                parts: Vec::new(),
            },
            id: request_id.to_string(),
            digest,
        }
    }

    fn operation_record(
        &self,
        entry_url: &str,
        id: &str,
    ) -> Result<Option<(String, String)>, ContractFault> {
        let query = format!(
            "{CONTRACT_PREFIXES}SELECT ?revision ?digest WHERE {{ GRAPH {} {{ <{entry_url}#operation-{id}> co:revision ?revision ; co:requestDigest ?digest }} }} LIMIT 2",
            self.catalog_iri()
        );
        let rows = self.select_rows(&query)?;
        if rows.is_empty() {
            return Ok(None);
        }
        let rev = contract_text(&rows[0], "revision");
        let digest = contract_text(&rows[0], "digest");
        if rows.len() != 1 || !is_contract_revision(&rev) || digest.len() != 64 {
            return Err(ContractFault::new(
                "store_error",
                "invalid contract operation record",
            ));
        }
        Ok(Some((rev, digest)))
    }

    fn receipt(&self, op: &ContractOperation) -> Result<Option<ContractReceipt>, ContractFault> {
        let Some((rev, digest)) = self.operation_record(&op.entry.url, &op.id)? else {
            return Ok(None);
        };
        if digest != op.digest {
            return Err(ContractFault::new(
                "request_id_conflict",
                "request_id already belongs to different input",
            )
            .with_request_id(&op.id));
        }
        Ok(Some(ContractReceipt {
            contract: op.entry.contract.clone(),
            edition: op.entry.edition.clone(),
            status: op.entry.status.clone(),
            revision: rev,
            request_id: op.id.clone(),
            url: op.entry.url.clone(),
            replay: false,
        }))
    }

    fn known_revision(&self, entry_url: &str) -> Result<Option<String>, ContractFault> {
        let query = format!(
            "{CONTRACT_PREFIXES}SELECT ?revision WHERE {{ GRAPH {} {{ <{entry_url}> co:revision ?revision }} }} LIMIT 2",
            self.catalog_iri()
        );
        let rows = self.select_rows(&query)?;
        if rows.is_empty() {
            return Ok(None);
        }
        let rev = contract_text(&rows[0], "revision");
        if rows.len() != 1 || !is_contract_revision(&rev) {
            return Err(ContractFault::new(
                "store_error",
                "invalid contract revision record",
            ));
        }
        Ok(Some(rev))
    }

    fn expected_clause(&self, entry_url: &str, revision: &str) -> String {
        if revision.is_empty() {
            format!(
                "FILTER NOT EXISTS {{ GRAPH {} {{ <{entry_url}> co:revision ?existingRevision }} }} ",
                self.catalog_iri()
            )
        } else {
            format!(
                "GRAPH {} {{ <{entry_url}> co:revision {} }} ",
                self.catalog_iri(),
                rdf_string(revision)
            )
        }
    }

    fn operation_sparql(&self, op: &ContractOperation, condition: &str) -> (String, String) {
        let cat = self.catalog_iri();
        let subj = op.subject();
        let rev_lit = rdf_string(&op.entry.revision);
        let match_clause = format!("GRAPH {cat} {{ {subj} co:revision {rev_lit} }}");
        let start = format!(
            "{CONTRACT_PREFIXES}INSERT {{ GRAPH {cat} {{ {subj} co:revision {rev_lit} ; co:requestDigest {} }} }} WHERE {{ {condition} FILTER NOT EXISTS {{ GRAPH {cat} {{ {subj} co:revision ?recorded }} }} }};\n",
            rdf_string(&op.digest)
        );
        (start, match_clause)
    }

    fn metadata_turtle(entry: &ContractEntry) -> String {
        // Always emit co:description even when empty so open-ontologies-web's
        // SELECT ?description matches every entry.
        let mut s = format!(
            "<{}> co:id {} ; co:edition {} ; co:status {} ; co:revision {} ; co:title {} ; co:description {} ; co:updated {}",
            entry.url,
            rdf_string(&entry.contract),
            rdf_string(&entry.edition),
            rdf_string(&entry.status),
            rdf_string(&entry.revision),
            rdf_string(&entry.title),
            rdf_string(&entry.description),
            rdf_string(&entry.updated_at),
        );
        if !entry.source_iri.is_empty() {
            s.push_str(&format!(" ; co:source <{}>", entry.source_iri));
        }
        if !entry.derived_from_revision.is_empty() {
            s.push_str(&format!(
                " ; co:derivedFromRevision {}",
                rdf_string(&entry.derived_from_revision)
            ));
        }
        for part in &entry.parts {
            s.push_str(&format!(" ; co:part {}", rdf_string(&part.name)));
        }
        s.push_str(" . ");
        s
    }

    fn row_entry(&self, row: &BTreeMap<String, String>) -> Result<ContractEntry, ContractFault> {
        let id = contract_text(row, "id");
        let edition = contract_text(row, "edition");
        let revision = contract_text(row, "revision");
        let status = contract_text(row, "status");
        let entry_url = self.entry_url(&id, &edition);
        let entry_raw = row.get("entry").map(String::as_str).unwrap_or("");
        let valid_pair = (edition == "draft" && status == "draft")
            || (is_contract_version(&edition) && status == "released");
        if !(is_contract_slug(&id)
            && is_contract_revision(&revision)
            && valid_pair
            && entry_raw == format!("<{entry_url}>"))
        {
            return Err(ContractFault::new(
                "store_error",
                "invalid contract catalog record",
            ));
        }
        let source_raw = row.get("source").map(String::as_str).unwrap_or("");
        let source = bare_iri(source_raw);
        if !source.is_empty() {
            let parsed = crate::rdf_bindings::iri(&source)
                .map_err(|_| ContractFault::new("store_error", "invalid contract source IRI"))?;
            if parsed.to_string() != source_raw {
                return Err(ContractFault::new(
                    "store_error",
                    "invalid contract source IRI",
                ));
            }
        }
        Ok(ContractEntry {
            contract: id.clone(),
            iri: self.contract_url(&id),
            edition,
            status,
            revision,
            title: contract_text(row, "title"),
            description: contract_text(row, "description"),
            source_iri: source,
            derived_from_revision: contract_text(row, "derived"),
            updated_at: contract_text(row, "updated"),
            url: entry_url,
            vocabulary_iri: format!("{}#", self.vocabulary_url(&id)),
            vocabulary_url: self.vocabulary_url(&id),
            parts: Vec::new(),
        })
    }

    fn read_parts(&self, entry: &mut ContractEntry) -> Result<(), ContractFault> {
        let query = format!(
            "{CONTRACT_PREFIXES}SELECT ?part WHERE {{ GRAPH {} {{ <{}> co:revision {} ; co:part ?part . }} }} ORDER BY ?part LIMIT 11",
            self.catalog_iri(),
            entry.url,
            rdf_string(&entry.revision)
        );
        let rows = self.select_rows(&query)?;
        if rows.is_empty() {
            return Err(ContractFault::new(
                "revision_conflict",
                "contract revision changed during the read",
            ));
        }
        if rows.len() > 10 {
            return Err(ContractFault::new(
                "store_error",
                "contract has too many documents",
            ));
        }
        for row in rows {
            let name = contract_text(&row, "part");
            if !is_valid_contract_part(&name) {
                return Err(ContractFault::new(
                    "store_error",
                    "invalid contract document name in catalog",
                ));
            }
            let url = format!(
                "{}/web-api/v1/contract-rdf?contract={}&edition={}&part={}&revision={}",
                self.origin,
                url_encode_component(&entry.contract),
                url_encode_component(&entry.edition),
                url_encode_component(&name),
                url_encode_component(&entry.revision),
            );
            entry.parts.push(ContractPart { name, url });
        }
        Ok(())
    }

    fn entry(&self, r: &ContractRef) -> Result<ContractEntry, ContractFault> {
        r.validate()?;
        let condition = match r.edition.as_deref().filter(|s| !s.is_empty()) {
            Some(ed) => format!("VALUES ?entry {{ <{}> }}", self.entry_url(&r.contract, ed)),
            None => format!("FILTER(?id={})", rdf_string(&r.contract)),
        };
        let query = format!(
            "{CONTRACT_PREFIXES}{CONTRACT_ENTRY_SELECT}{condition} GRAPH {} {{{CONTRACT_ENTRY_FIELDS}}} }} ORDER BY DESC(?status) DESC(?updated) DESC(?edition) LIMIT 1",
            self.catalog_iri()
        );
        let rows = self.select_rows(&query)?;
        if rows.is_empty() {
            return Err(ContractFault::new(
                "not_found",
                "contract edition not found",
            ));
        }
        let mut entry = self.row_entry(&rows[0])?;
        if let Some(expected) = r.revision.as_deref().filter(|s| !s.is_empty()) {
            if entry.revision != expected {
                return Err(ContractFault::new(
                    "revision_conflict",
                    "contract revision has changed",
                )
                .with_current_revision(entry.revision));
            }
        }
        self.read_parts(&mut entry)?;
        Ok(entry)
    }

    fn document(&self, entry: &ContractEntry, part: &str) -> Result<String, ContractFault> {
        if !is_valid_contract_part(part) {
            return Err(ContractFault::new(
                "invalid_arguments",
                "invalid contract document name",
            ));
        }
        if !entry.parts.iter().any(|p| p.name == part) {
            return Err(ContractFault::new(
                "not_found",
                "contract document not found",
            ));
        }
        let query = format!(
            "{CONTRACT_PREFIXES}SELECT ?s ?p ?o WHERE {{ GRAPH {} {{ <{}> co:revision {} ; co:part {} . }} OPTIONAL {{ GRAPH {} {{ ?s ?p ?o }} }} }} ORDER BY ?s ?p ?o LIMIT {}",
            self.catalog_iri(),
            entry.url,
            rdf_string(&entry.revision),
            rdf_string(part),
            Self::part_graph(&entry.url, part),
            CONTRACT_ROWS + 1
        );
        let rows = self.select_rows(&query)?;
        if rows.is_empty() {
            return Err(ContractFault::new(
                "revision_conflict",
                "contract revision changed during the read",
            ));
        }
        if rows.len() > CONTRACT_ROWS {
            return Err(ContractFault::new(
                "output_limit",
                "contract document exceeds triple limit",
            ));
        }
        let mut out = String::new();
        for row in rows {
            if let (Some(s), Some(p), Some(o)) = (row.get("s"), row.get("p"), row.get("o")) {
                if !s.is_empty() {
                    out.push_str(s);
                    out.push(' ');
                    out.push_str(p);
                    out.push(' ');
                    out.push_str(o);
                    out.push_str(" .\n");
                }
            }
        }
        if out.len() > CONTRACT_LIMIT {
            return Err(ContractFault::new(
                "output_limit",
                "contract document exceeds size limit",
            ));
        }
        Ok(out)
    }

    fn valid_search(q: &str, status: &str, offset: i64) -> Result<(), ContractFault> {
        if q.len() > 512 || !(0..=10000).contains(&offset) {
            return Err(ContractFault::new(
                "invalid_arguments",
                "query must be at most 512 bytes and offset between 0 and 10000",
            ));
        }
        if !status.is_empty() && status != "draft" && status != "released" {
            return Err(ContractFault::new(
                "invalid_arguments",
                "status must be draft or released",
            ));
        }
        Ok(())
    }

    fn list(
        &self,
        q: &str,
        status: &str,
        offset: i64,
    ) -> Result<(Vec<ContractEntry>, bool), ContractFault> {
        Self::valid_search(q, status, offset)?;
        let mut query = format!(
            "{CONTRACT_PREFIXES}{CONTRACT_ENTRY_SELECT}GRAPH {} {{{CONTRACT_ENTRY_FIELDS}}} FILTER(STRSTARTS(STR(?entry), {})) ",
            self.catalog_iri(),
            rdf_string(&format!("{}/contracts/", self.origin))
        );
        if !status.is_empty() {
            query.push_str(&format!("FILTER(?status={}) ", rdf_string(status)));
        }
        if !q.is_empty() {
            query.push_str(&format!(
                "FILTER(CONTAINS(LCASE(CONCAT(?id,\" \",?title,\" \",?description,\" \",STR(?entry))),LCASE({}))) ",
                rdf_string(q)
            ));
        }
        query.push_str(&format!(
            "}} ORDER BY DESC(?updated) ?entry LIMIT {} OFFSET {offset}",
            CONTRACT_PAGE + 1
        ));
        let rows = self.select_rows(&query)?;
        let more = rows.len() > CONTRACT_PAGE;
        let mut out = Vec::with_capacity(rows.len().min(CONTRACT_PAGE));
        for row in rows.iter().take(CONTRACT_PAGE) {
            out.push(self.row_entry(row)?);
        }
        Ok((out, more))
    }

    fn terms(
        &self,
        q: &str,
        status: &str,
        offset: i64,
        entry: Option<&ContractEntry>,
        exact_iri: bool,
    ) -> Result<(Vec<ContractTerm>, bool), ContractFault> {
        Self::valid_search(q, status, offset)?;
        let mut pattern = CONTRACT_TERM_VALUES.to_string();
        if !q.is_empty() {
            if exact_iri {
                let parsed = crate::rdf_bindings::iri(q)
                    .map_err(|_| ContractFault::new("invalid_arguments", "iri must be absolute"))?;
                if parsed.to_string() != format!("<{q}>") {
                    return Err(ContractFault::new(
                        "invalid_arguments",
                        "iri must be absolute",
                    ));
                }
                pattern = format!("VALUES ?s {{ {parsed} }} {pattern}");
            } else {
                pattern.push_str(&format!(
                    "FILTER(CONTAINS(LCASE(CONCAT(STR(?s),\" \",COALESCE(STR(?lv),\"\"),\" \",COALESCE(STR(?dv),\"\"))),LCASE({}))) ",
                    rdf_string(q)
                ));
            }
        } else if entry.is_none() {
            return Err(ContractFault::new(
                "invalid_arguments",
                "term search requires a query",
            ));
        }
        let contract_scope =
            "?entry co:id ?id ; co:edition ?edition ; co:status ?status ; co:revision ?revision ; co:part \"ontology\" .";
        let extra = if let Some(e) = entry {
            format!(
                "VALUES ?entry {{ <{}> }} FILTER(?revision={}) ",
                e.url,
                rdf_string(&e.revision)
            )
        } else {
            let mut s = format!(
                "FILTER(STRSTARTS(STR(?entry),{})) ",
                rdf_string(&format!("{}/contracts/", self.origin))
            );
            if !status.is_empty() {
                s.push_str(&format!("FILTER(?status={}) ", rdf_string(status)));
            }
            s
        };
        let mut branch = format!(
            "{{ GRAPH {} {{ {contract_scope} }} {extra} BIND(IRI(CONCAT(STR(?entry),\"#graph-ontology\")) AS ?graph) GRAPH ?graph {{ ?s ?termProperty ?termValue . FILTER(isIRI(?s)) {pattern} }} }}",
            self.catalog_iri()
        );
        if entry.is_none() && status.is_empty() {
            branch = format!("{{ {PUBLIC_DECLARATIONS}{pattern} }} UNION {branch}");
        }
        let query = format!(
            "{CONTRACT_PREFIXES}SELECT ?s ?entry ?id ?edition ?status ?revision (MIN(?labelValue) AS ?label) (MIN(?descriptionValue) AS ?definition) (MIN(STR(?defined)) AS ?source) WHERE {{ {branch} }} GROUP BY ?s ?entry ?id ?edition ?status ?revision ORDER BY ?s ?entry LIMIT {} OFFSET {offset}",
            CONTRACT_PAGE + 1
        );
        let rows = self.select_rows(&query)?;
        if let Some(e) = entry {
            if rows.is_empty() {
                let mut verify = e.clone();
                verify.parts.clear();
                self.read_parts(&mut verify)?;
            }
        }
        let more = rows.len() > CONTRACT_PAGE;
        let mut out = Vec::with_capacity(rows.len().min(CONTRACT_PAGE));
        for row in rows.iter().take(CONTRACT_PAGE) {
            let raw_label = contract_text(row, "label");
            let raw_def = contract_text(row, "definition");
            out.push(ContractTerm {
                iri: bare_iri(row.get("s").map(String::as_str).unwrap_or("")),
                label: if raw_label.len() > 1 {
                    raw_label[1..].to_string()
                } else {
                    String::new()
                },
                definition: if raw_def.len() > 1 {
                    raw_def[1..].to_string()
                } else {
                    String::new()
                },
                source_iri: contract_text(row, "source"),
                contract: contract_text(row, "id"),
                edition: contract_text(row, "edition"),
                status: contract_text(row, "status"),
                revision: contract_text(row, "revision"),
                contract_url: bare_iri(row.get("entry").map(String::as_str).unwrap_or("")),
            });
        }
        Ok((out, more))
    }

    fn verify_update(
        &self,
        op: &ContractOperation,
        query: &str,
        draft_url: &str,
        expected: &str,
    ) -> Result<ContractReceipt, ContractFault> {
        let update_res = self.graph.sparql_update(query);
        if let Some(mut rec) = self.receipt(op)? {
            rec.replay = rec.revision != op.entry.revision;
            return Ok(rec);
        }
        if let Err(e) = update_res {
            return Err(ContractFault::new(
                "native_update_rejected",
                format!("native engine rejected the contract update: {e}"),
            )
            .with_request_id(&op.id));
        }
        if draft_url != op.entry.url {
            if let Some(rev) = self.known_revision(&op.entry.url)? {
                return Err(ContractFault::new(
                    "version_exists",
                    "this released version already exists",
                )
                .with_current_revision(rev)
                .with_request_id(&op.id));
            }
        }
        let current = self.known_revision(draft_url)?.unwrap_or_default();
        if current == expected {
            return Err(ContractFault::new(
                "write_outcome_unknown",
                "no receipt was recorded for the update",
            )
            .with_request_id(&op.id));
        }
        Err(ContractFault::new("revision_conflict", "draft revision has changed")
            .with_current_revision(current)
            .with_request_id(&op.id))
    }
}

fn normalize_contract_documents(
    docs: BTreeMap<String, String>,
) -> Result<Vec<(String, String)>, ContractFault> {
    let raw_total: usize = docs.values().map(String::len).sum();
    if raw_total > CONTRACT_LIMIT {
        return Err(ContractFault::new(
            "input_too_large",
            "contract Turtle exceeds the 384 KiB combined limit",
        ));
    }
    let mut out = Vec::with_capacity(docs.len());
    let mut total_bytes = 0usize;
    let mut total_triples = 0usize;

    for (index, (name, content)) in docs.into_iter().enumerate() {
        let (quads, _) = GraphStore::parse_inline_document_with_prefixes("turtle", &content)
            .map_err(|_| {
                ContractFault::new("invalid_turtle", format!("could not parse Turtle for {name}"))
            })?;
        if GraphStore::quads_have_file_iri(&quads) {
            return Err(ContractFault::new(
                "invalid_arguments",
                format!("document {name} must not contain file:// IRIs"),
            ));
        }
        let mut bnode_map: HashMap<String, String> = HashMap::new();
        let mut scope_bnode = |id: &str| -> String {
            if let Some(existing) = bnode_map.get(id) {
                return existing.clone();
            }
            let next = format!("_:doc{index}_{}", bnode_map.len());
            bnode_map.insert(id.to_string(), next.clone());
            next
        };
        let mut nt = String::new();
        for q in quads {
            let s = match q.subject {
                NamedOrBlankNode::NamedNode(n) => n.to_string(),
                NamedOrBlankNode::BlankNode(b) => scope_bnode(b.as_str()),
            };
            let p = q.predicate.to_string();
            let o = match q.object {
                Term::NamedNode(n) => n.to_string(),
                Term::BlankNode(b) => scope_bnode(b.as_str()),
                Term::Literal(l) => l.to_string(),
            };
            nt.push_str(&s);
            nt.push(' ');
            nt.push_str(&p);
            nt.push(' ');
            nt.push_str(&o);
            nt.push_str(" .\n");
            total_triples += 1;
        }
        total_bytes += nt.len();
        if total_bytes > CONTRACT_LIMIT || total_triples > CONTRACT_ROWS {
            return Err(ContractFault::new(
                "input_too_large",
                "parsed contract exceeds the 384 KiB / 3000 triple limit",
            ));
        }
        out.push((name, nt));
    }
    Ok(out)
}

fn validate_contract_sample(ontology: &str, shapes: &str, sample: &str) -> serde_json::Value {
    if shapes.trim().is_empty() {
        return serde_json::json!({
            "conforms": serde_json::Value::Null,
            "complete": false,
            "reason": "no_shapes",
        });
    }
    let store = Arc::new(GraphStore::new());
    if let Err(_) = store.load_turtle(ontology, None) {
        return serde_json::json!({
            "conforms": serde_json::Value::Null,
            "complete": false,
            "reason": "invalid_ontology_turtle",
        });
    }
    if let Err(_) = store.load_turtle(sample, None) {
        return serde_json::json!({
            "conforms": serde_json::Value::Null,
            "complete": false,
            "reason": "invalid_sample_turtle",
        });
    }
    let raw = match crate::shacl::ShaclValidator::validate(&store, shapes) {
        Ok(r) => r,
        Err(_) => {
            return serde_json::json!({
                "conforms": serde_json::Value::Null,
                "complete": false,
                "reason": "shacl_error",
            });
        }
    };
    let mut report: serde_json::Value = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(_) => {
            return serde_json::json!({
                "conforms": serde_json::Value::Null,
                "complete": false,
                "reason": "invalid_shacl_report",
            });
        }
    };
    let conforms = report.get("conforms").and_then(|v| v.as_bool());
    let focus_nodes = report
        .get("focus_nodes")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let skipped = report
        .get("skipped_constraints")
        .and_then(|v| v.as_array())
        .map(|a| !a.is_empty())
        .unwrap_or(false);
    let scope_complete = report
        .get("scope")
        .and_then(|s| s.get("complete"))
        .and_then(|v| v.as_bool());

    if raw.len() > 64 * 1024 {
        let mut compact = serde_json::Map::new();
        compact.insert("conforms".into(), serde_json::json!(conforms));
        compact.insert("focus_nodes".into(), serde_json::json!(focus_nodes));
        if let Some(vc) = report.get("violation_count") {
            compact.insert("violation_count".into(), vc.clone());
        }
        compact.insert("details_omitted".into(), serde_json::json!(true));
        report = serde_json::Value::Object(compact);
    }

    let (complete, reason) = if skipped {
        (false, Some("skipped_constraints"))
    } else if scope_complete == Some(false) {
        (false, Some("incomplete_scope"))
    } else if focus_nodes == 0 {
        (false, Some("no_focus_nodes"))
    } else if conforms.is_none() {
        (false, Some("undetermined"))
    } else {
        (true, None)
    };

    let mut out = serde_json::Map::new();
    out.insert("conforms".into(), serde_json::json!(conforms));
    out.insert("complete".into(), serde_json::json!(complete));
    if let Some(r) = reason {
        out.insert("reason".into(), serde_json::json!(r));
    }
    out.insert("report".into(), report);
    serde_json::Value::Object(out)
}

#[tool_router(router = contract_tool_router, vis = "pub(crate)")]
impl OpenOntologiesServer {
    #[tool(
        name = "onto_contract_save_draft",
        description = "Create or replace one public draft. Creation requires an absent draft. Supply expected_revision when editing. A caller-chosen request_id identifies the transaction, including when the reply is lost."
    )]
    pub async fn onto_contract_save_draft(
        &self,
        Parameters(input): Parameters<ContractSaveDraftInput>,
    ) -> String {
        let Some(origin) = self.mcp_options.contracts_origin.as_deref() else {
            return ContractFault::new("feature_unavailable", "The contract registry is disabled.")
                .to_json_string();
        };
        let res = (|| -> Result<serde_json::Value, ContractFault> {
            let expected = input.expected_revision.as_deref().unwrap_or("");
            if !is_contract_slug(&input.contract)
                || !is_contract_request_id(&input.request_id)
                || (!expected.is_empty() && !is_contract_revision(expected))
            {
                return Err(ContractFault::new(
                    "invalid_arguments",
                    "invalid contract, request_id or expected_revision",
                ));
            }
            let desc = input.description.as_deref().unwrap_or("");
            let examples_len = input.examples.as_ref().map(|m| m.len()).unwrap_or(0);
            if input.title.trim().is_empty()
                || input.title.len() > 240
                || desc.len() > 4000
                || input.ontology_turtle.trim().is_empty()
                || examples_len > 8
            {
                return Err(ContractFault::new(
                    "invalid_arguments",
                    "provide a title, Turtle ontology and at most eight named examples",
                ));
            }
            let source_iri = input.source_iri.as_deref().unwrap_or("");
            if !source_iri.is_empty() {
                let parsed = crate::rdf_bindings::iri(source_iri).map_err(|_| {
                    ContractFault::new(
                        "invalid_arguments",
                        "source_iri must be an absolute non-file IRI",
                    )
                })?;
                if parsed.to_string() != format!("<{source_iri}>")
                    || source_iri.len() > 2048
                    || source_iri.to_ascii_lowercase().starts_with("file:")
                {
                    return Err(ContractFault::new(
                        "invalid_arguments",
                        "source_iri must be an absolute non-file IRI",
                    ));
                }
            }
            let mut documents = BTreeMap::new();
            documents.insert("ontology".to_string(), input.ontology_turtle.clone());
            if let Some(shapes) = input.shapes_turtle.as_deref().filter(|s| !s.is_empty()) {
                documents.insert("shapes".to_string(), shapes.to_string());
            }
            if let Some(ref examples) = input.examples {
                for (name, doc) in examples {
                    if !is_contract_slug(name) || doc.trim().is_empty() {
                        return Err(ContractFault::new(
                            "invalid_arguments",
                            "example names must be lowercase slugs and content must be Turtle",
                        ));
                    }
                    documents.insert(format!("example-{name}"), doc.clone());
                }
            }

            let catalog = ContractCatalog {
                origin,
                graph: &self.graph,
            };
            let mut op = catalog.operation(&input.contract, "draft", &input.request_id, &input);
            if let Some(mut rec) = catalog.receipt(&op)? {
                rec.replay = true;
                return Ok(serde_json::json!({
                    "ok": true,
                    "receipt": rec,
                    "replayed": true,
                    "persistent_store_modified": false,
                }));
            }
            let normalized = normalize_contract_documents(documents)?;
            op.entry.revision = new_contract_revision();
            op.entry.title = input.title.clone();
            op.entry.description = desc.to_string();
            op.entry.source_iri = source_iri.to_string();
            op.entry.updated_at = utc_now_rfc3339_nanos();
            let cat_iri = catalog.catalog_iri();
            let entry_term = format!("<{}>", op.entry.url);
            let condition = catalog.expected_clause(&op.entry.url, expected);
            let (start, match_clause) = catalog.operation_sparql(&op, &condition);

            let mut query = String::new();
            query.push_str(&start);
            query.push_str(&format!(
                "DELETE {{ GRAPH ?graph {{ ?s ?p ?o }} }} WHERE {{ {match_clause} GRAPH {cat_iri} {{ {entry_term} co:part ?part }} FILTER(REGEX(STR(?part), \"^(ontology|shapes|example-[a-z][a-z0-9-]{{0,62}})$\")) BIND(IRI(CONCAT({}, STR(?part))) AS ?graph) GRAPH ?graph {{ ?s ?p ?o }} }};\n",
                rdf_string(&format!("{}#graph-", op.entry.url))
            ));
            query.push_str(&format!(
                "DELETE {{ GRAPH {cat_iri} {{ {entry_term} ?p ?o }} }} WHERE {{ {match_clause} GRAPH {cat_iri} {{ {entry_term} ?p ?o }} }};\n"
            ));
            let mut graphs = String::new();
            for (name, turtle) in normalized {
                op.entry.parts.push(ContractPart {
                    name: name.clone(),
                    url: String::new(),
                });
                graphs.push_str(&format!(
                    "GRAPH {} {{\n{turtle}}}\n",
                    ContractCatalog::part_graph(&op.entry.url, &name)
                ));
            }
            query.push_str(&format!(
                "INSERT {{ GRAPH {cat_iri} {{ {} }}\n{graphs} }} WHERE {{ {match_clause} }}",
                ContractCatalog::metadata_turtle(&op.entry)
            ));
            let rec = catalog.verify_update(&op, &query, &op.entry.url, expected)?;
            Ok(serde_json::json!({
                "ok": true,
                "receipt": rec,
                "replayed": rec.replay,
                "persistent_store_modified": !rec.replay,
            }))
        })();
        match res {
            Ok(v) => v.to_string(),
            Err(f) => f.to_json_string(),
        }
    }

    #[tool(
        name = "onto_contract_publish",
        description = "Freeze the specified draft revision under a new public release version. An existing version is immutable through these tools."
    )]
    pub async fn onto_contract_publish(
        &self,
        Parameters(input): Parameters<ContractPublishInput>,
    ) -> String {
        let Some(origin) = self.mcp_options.contracts_origin.as_deref() else {
            return ContractFault::new("feature_unavailable", "The contract registry is disabled.")
                .to_json_string();
        };
        let res = (|| -> Result<serde_json::Value, ContractFault> {
            if !is_contract_slug(&input.contract)
                || !is_contract_version(&input.version)
                || !is_contract_request_id(&input.request_id)
                || !is_contract_revision(&input.expected_revision)
            {
                return Err(ContractFault::new(
                    "invalid_arguments",
                    "invalid contract, version, request_id or expected_revision",
                ));
            }
            let catalog = ContractCatalog {
                origin,
                graph: &self.graph,
            };
            let mut op = catalog.operation(&input.contract, &input.version, &input.request_id, &input);
            if let Some(mut rec) = catalog.receipt(&op)? {
                rec.replay = true;
                return Ok(serde_json::json!({
                    "ok": true,
                    "receipt": rec,
                    "replayed": true,
                    "persistent_store_modified": false,
                }));
            }
            let draft = catalog.entry(&ContractRef {
                contract: input.contract.clone(),
                edition: Some("draft".to_string()),
                revision: Some(input.expected_revision.clone()),
            })?;
            op.entry.revision = new_contract_revision();
            op.entry.title = draft.title.clone();
            op.entry.description = draft.description.clone();
            op.entry.source_iri = draft.source_iri.clone();
            op.entry.parts = draft.parts.clone();
            op.entry.derived_from_revision = draft.revision.clone();
            op.entry.updated_at = utc_now_rfc3339_nanos();

            let condition = format!(
                "{}{}",
                catalog.expected_clause(&op.entry.url, ""),
                catalog.expected_clause(&draft.url, &draft.revision)
            );
            let (start, match_clause) = catalog.operation_sparql(&op, &condition);
            let mut graph_pairs = String::new();
            for part in &draft.parts {
                graph_pairs.push_str(&format!(
                    "({} {}) ",
                    ContractCatalog::part_graph(&draft.url, &part.name),
                    ContractCatalog::part_graph(&op.entry.url, &part.name)
                ));
            }
            let query = format!(
                "{start}INSERT {{ GRAPH ?destination {{ ?s ?p ?o }} }} WHERE {{ {match_clause} VALUES (?source ?destination) {{ {graph_pairs} }} GRAPH ?source {{ ?s ?p ?o }} }};\nINSERT {{ GRAPH {} {{ {} }} }} WHERE {{ {match_clause} }}",
                catalog.catalog_iri(),
                ContractCatalog::metadata_turtle(&op.entry)
            );
            let rec = catalog.verify_update(&op, &query, &draft.url, &input.expected_revision)?;
            Ok(serde_json::json!({
                "ok": true,
                "receipt": rec,
                "replayed": rec.replay,
                "persistent_store_modified": !rec.replay,
            }))
        })();
        match res {
            Ok(v) => v.to_string(),
            Err(f) => f.to_json_string(),
        }
    }

    #[tool(
        name = "onto_contract_search",
        description = "Search contract editions and vocabulary terms in the public default graph and registered contract graphs. Results identify the edition and status where recorded."
    )]
    pub async fn onto_contract_search(
        &self,
        Parameters(input): Parameters<ContractSearchInput>,
    ) -> String {
        let Some(origin) = self.mcp_options.contracts_origin.as_deref() else {
            return ContractFault::new("feature_unavailable", "The contract registry is disabled.")
                .to_json_string();
        };
        let res = (|| -> Result<serde_json::Value, ContractFault> {
            let kind = input.kind.as_deref().unwrap_or("");
            if !matches!(kind, "" | "all" | "contract" | "term") {
                return Err(ContractFault::new(
                    "invalid_arguments",
                    "kind must be all, contract or term",
                ));
            }
            let q = input.query.as_deref().unwrap_or("").trim();
            let status = input.status.as_deref().unwrap_or("");
            let offset = input.offset.unwrap_or(0);
            let catalog = ContractCatalog {
                origin,
                graph: &self.graph,
            };
            let mut out = serde_json::Map::new();
            out.insert("page_size".into(), serde_json::json!(CONTRACT_PAGE));
            out.insert("offset".into(), serde_json::json!(offset));
            if kind != "term" {
                let (found, more) = catalog.list(q, status, offset)?;
                out.insert("contracts".into(), serde_json::json!(found));
                out.insert("contracts_has_more".into(), serde_json::json!(more));
            }
            if kind == "term" || (kind != "contract" && !q.is_empty()) {
                let (found, more) = catalog.terms(q, status, offset, None, false)?;
                out.insert("terms".into(), serde_json::json!(found));
                out.insert("terms_has_more".into(), serde_json::json!(more));
            }
            Ok(serde_json::Value::Object(out))
        })();
        match res {
            Ok(v) => v.to_string(),
            Err(f) => f.to_json_string(),
        }
    }

    #[tool(
        name = "onto_contract_get",
        description = "Read a contract edition or look up a vocabulary term by exact IRI. Optionally return one Turtle document or look up a previous mutation by request_id."
    )]
    pub async fn onto_contract_get(
        &self,
        Parameters(mut input): Parameters<ContractGetInput>,
    ) -> String {
        let Some(origin) = self.mcp_options.contracts_origin.as_deref() else {
            return ContractFault::new("feature_unavailable", "The contract registry is disabled.")
                .to_json_string();
        };
        let res = (|| -> Result<serde_json::Value, ContractFault> {
            let has_contract = input.contract.as_deref().is_some_and(|s| !s.is_empty());
            let has_iri = input.iri.as_deref().is_some_and(|s| !s.is_empty());
            if has_contract == has_iri {
                return Err(ContractFault::new(
                    "invalid_arguments",
                    "provide exactly one of contract or iri",
                ));
            }
            let catalog = ContractCatalog {
                origin,
                graph: &self.graph,
            };
            if let Some(iri) = input.iri.as_deref().filter(|s| !s.is_empty()) {
                if input.part.as_deref().is_some_and(|s| !s.is_empty())
                    || input.request_id.as_deref().is_some_and(|s| !s.is_empty())
                {
                    return Err(ContractFault::new(
                        "invalid_arguments",
                        "part and request_id require a contract slug",
                    ));
                }
                let prefix = format!("{origin}/contracts/");
                if let Some(path) = iri.strip_prefix(&prefix) {
                    let (id, edition_opt) = match path.split_once('/') {
                        Some((id, ed)) => (id, Some(ed)),
                        None => (path, None),
                    };
                    if let (Some(in_ed), Some(iri_ed)) =
                        (input.edition.as_deref().filter(|s| !s.is_empty()), edition_opt)
                    {
                        if in_ed != iri_ed {
                            return Err(ContractFault::new(
                                "invalid_arguments",
                                "IRI and edition disagree",
                            ));
                        }
                    }
                    input.contract = Some(id.to_string());
                    if let Some(iri_ed) = edition_opt {
                        input.edition = Some(iri_ed.to_string());
                    }
                } else {
                    let mut scope = None;
                    if input.edition.as_deref().is_some_and(|s| !s.is_empty())
                        || input.revision.as_deref().is_some_and(|s| !s.is_empty())
                    {
                        let vocab_prefix = format!("{origin}/vocab/");
                        let Some(path) = iri.strip_prefix(&vocab_prefix) else {
                            return Err(ContractFault::new(
                                "invalid_arguments",
                                "edition filtering requires a managed vocabulary IRI",
                            ));
                        };
                        let Some((id, _)) = path.split_once('#') else {
                            return Err(ContractFault::new(
                                "invalid_arguments",
                                "edition filtering requires a managed vocabulary IRI",
                            ));
                        };
                        scope = Some(catalog.entry(&ContractRef {
                            contract: id.to_string(),
                            edition: input.edition.clone(),
                            revision: input.revision.clone(),
                        })?);
                    }
                    let (terms, more) = catalog.terms(iri, "", 0, scope.as_ref(), true)?;
                    return Ok(serde_json::json!({
                        "terms": terms,
                        "terms_has_more": more,
                    }));
                }
            }

            let cref = ContractRef {
                contract: input.contract.unwrap_or_default(),
                edition: input.edition.clone(),
                revision: input.revision.clone(),
            };
            if let Some(rid) = input.request_id.as_deref().filter(|s| !s.is_empty()) {
                cref.validate()?;
                let edition = cref.edition.as_deref().unwrap_or("");
                if edition.is_empty()
                    || input.part.as_deref().is_some_and(|s| !s.is_empty())
                    || cref.revision.as_deref().is_some_and(|s| !s.is_empty())
                    || !is_contract_request_id(rid)
                {
                    return Err(ContractFault::new(
                        "invalid_arguments",
                        "receipt lookup requires contract, edition and valid request_id",
                    ));
                }
                let url = catalog.entry_url(&cref.contract, edition);
                let Some((rev, _)) = catalog.operation_record(&url, rid)? else {
                    return Err(ContractFault::new("not_found", "request_id was not found"));
                };
                return Ok(serde_json::json!({
                    "contract": cref.contract,
                    "edition": edition,
                    "request_id": rid,
                    "revision": rev,
                    "url": url,
                }));
            }

            let entry = catalog.entry(&cref)?;
            let mut out = serde_json::Map::new();
            out.insert("contract".into(), serde_json::json!(entry));
            if let Some(part) = input.part.as_deref().filter(|s| !s.is_empty()) {
                let doc = catalog.document(&entry, part)?;
                out.insert("part".into(), serde_json::json!(part));
                out.insert("format".into(), serde_json::json!("ntriples"));
                out.insert("turtle".into(), serde_json::json!(doc));
            }
            Ok(serde_json::Value::Object(out))
        })();
        match res {
            Ok(v) => v.to_string(),
            Err(f) => f.to_json_string(),
        }
    }

    #[tool(
        name = "onto_contract_compare",
        description = "Compare two exact contract editions. Compare RDF and SHACL, then run the same named examples against both editions in isolation. Reports compatibility for those examples."
    )]
    pub async fn onto_contract_compare(
        &self,
        Parameters(input): Parameters<ContractCompareInput>,
    ) -> String {
        let Some(origin) = self.mcp_options.contracts_origin.as_deref() else {
            return ContractFault::new("feature_unavailable", "The contract registry is disabled.")
                .to_json_string();
        };
        let res = (|| -> Result<serde_json::Value, ContractFault> {
            let examples_len = input.examples.as_ref().map(|m| m.len()).unwrap_or(0);
            if input.old.edition.as_deref().unwrap_or("").is_empty()
                || input.new.edition.as_deref().unwrap_or("").is_empty()
                || examples_len > 8
            {
                return Err(ContractFault::new(
                    "invalid_arguments",
                    "select both editions explicitly and provide at most eight inline examples",
                ));
            }
            let catalog = ContractCatalog {
                origin,
                graph: &self.graph,
            };
            let old_entry = catalog.entry(&input.old)?;
            let new_entry = catalog.entry(&input.new)?;
            let entries = [old_entry, new_entry];
            let mut ontology = [String::new(), String::new()];
            let mut shapes = [String::new(), String::new()];
            let mut samples: Vec<(String, &'static str, String)> = Vec::new();
            for (i, entry) in entries.iter().enumerate() {
                let side = if i == 0 { "old" } else { "new" };
                for part in &entry.parts {
                    let text = catalog.document(entry, &part.name)?;
                    match part.name.as_str() {
                        "ontology" => ontology[i] = text,
                        "shapes" => shapes[i] = text,
                        other => {
                            let sname = other.strip_prefix("example-").unwrap_or(other).to_string();
                            samples.push((sname, side, text));
                        }
                    }
                }
            }
            let mut inline_bytes = 0usize;
            if let Some(ref examples) = input.examples {
                for (name, doc) in examples {
                    if !is_contract_slug(name) || doc.trim().is_empty() {
                        return Err(ContractFault::new(
                            "invalid_arguments",
                            "inline example names must be lowercase slugs and content must be Turtle",
                        ));
                    }
                    inline_bytes += doc.len();
                    samples.push((name.clone(), "inline", doc.clone()));
                }
            }
            if inline_bytes > CONTRACT_LIMIT {
                return Err(ContractFault::new(
                    "input_too_large",
                    "inline Turtle examples exceed the 384 KiB combined limit",
                ));
            }
            samples.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));

            let mut diffs = serde_json::Map::new();
            let mut diffs_exact = true;
            for (label, docs) in [("ontology", &ontology), ("shapes", &shapes)] {
                if docs[0].is_empty() && docs[1].is_empty() {
                    continue;
                }
                let report = crate::ontology::OntologyService::diff(&docs[0], &docs[1])
                    .map_err(|e| ContractFault::new("diff_error", e.to_string()))?;
                let val: serde_json::Value = serde_json::from_str(&report)
                    .unwrap_or_else(|_| serde_json::json!({"raw": report}));
                let exact = val.get("exact").and_then(|v| v.as_bool()).unwrap_or(true);
                diffs_exact = diffs_exact && exact;
                diffs.insert(label.to_string(), val);
            }

            let mut results = Vec::with_capacity(samples.len());
            let mut complete = !samples.is_empty();
            let mut old_to_new: Vec<String> = Vec::new();
            let mut new_to_old: Vec<String> = Vec::new();
            for (name, side, doc) in &samples {
                let old_v = validate_contract_sample(&ontology[0], &shapes[0], doc);
                let new_v = validate_contract_sample(&ontology[1], &shapes[1], doc);
                let old_ok = old_v["complete"].as_bool().unwrap_or(false);
                let new_ok = new_v["complete"].as_bool().unwrap_or(false);
                let change = if old_ok && new_ok {
                    let oc = old_v["conforms"].as_bool().unwrap_or(false);
                    let nc = new_v["conforms"].as_bool().unwrap_or(false);
                    if oc && !nc {
                        old_to_new.push(format!("{side}/{name}"));
                        "old_accepts_new_rejects"
                    } else if !oc && nc {
                        new_to_old.push(format!("{side}/{name}"));
                        "new_accepts_old_rejects"
                    } else {
                        "same_verdict"
                    }
                } else {
                    complete = false;
                    "undetermined"
                };
                results.push(serde_json::json!({
                    "name": name,
                    "origin": side,
                    "old": old_v,
                    "new": new_v,
                    "change": change,
                }));
            }

            Ok(serde_json::json!({
                "old": entries[0],
                "new": entries[1],
                "diff": serde_json::Value::Object(diffs),
                "diff_exact": diffs_exact,
                "samples": results,
                "validation_complete": complete,
                "complete": complete && diffs_exact,
                "old_accepts_new_rejects": old_to_new,
                "new_accepts_old_rejects": new_to_old,
                "scope": "these examples, selected editions and supplied declarations",
                "persistent_store_modified": false,
            }))
        })();
        match res {
            Ok(v) => v.to_string(),
            Err(f) => f.to_json_string(),
        }
    }
}
