// SPDX-FileCopyrightText: 2026 Fabio Rovai
// Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
// SPDX-License-Identifier: MIT

//! Combined OWL+SHACL co-evolution validator (#33, K-CAP 2025).
//!
//! The K-CAP 2025 paper "Co-evolving OWL ontologies and SHACL shapes" shows
//! that validating SHACL against ABox data alone misses constraints that
//! become satisfiable only after OWL inference (`rdfs:subClassOf` transitive
//! closure, `owl:sameAs`, domain/range propagation). The co-evolve check
//! materialises OWL entailments first, then runs SHACL against the closure.
//!
//! This is a structural extension of the existing `onto_shacl` and
//! `onto_shacl_check`: same SHACL semantics, but the validator sees the
//! reasoner's output instead of the raw ABox.
//!
//! ## Bounded scope
//!
//! - Profile: `owl-rl` (the standard for SHACL co-evolution per the paper).
//! - Operates on a **sandbox copy** of the graph so the caller's ABox is
//!   not permanently materialised.
//! - Returns a unified report: pre-reasoning conformance, post-reasoning
//!   conformance, and the count of triples the reasoner added.

use crate::graph::GraphStore;
use crate::reason::Reasoner;
use crate::shacl::ShaclValidator;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

mod worker;
pub(crate) use worker::bounded_incremental_check;
#[doc(hidden)]
pub use worker::{WORKER_ARG, run_worker_stdio};

/// Report from a co-evolve check.
#[derive(Clone, Debug, Serialize)]
pub struct CoevolveReport {
    /// Conformance verdict against the un-materialised graph (matches
    /// `onto_shacl`'s output).
    pub pre_reasoning: String,
    /// Conformance verdict against the OWL-RL closure. This is the verdict
    /// that matters for SHACL co-evolution.
    pub post_reasoning: String,
    /// Triples added by OWL-RL materialisation.
    pub triples_inferred: usize,
    /// The reasoner profile run (e.g. "owl-rl").
    pub profile: String,
}

/// Run combined OWL+SHACL validation. The original `graph` is NOT mutated —
/// reasoning happens against a sandbox copy.
pub fn coevolve_check(
    graph: &Arc<GraphStore>,
    shapes_ttl: &str,
    profile: &str,
) -> anyhow::Result<CoevolveReport> {
    let pre = ShaclValidator::validate(graph, shapes_ttl)?;

    // Sandbox: copy current triples into a fresh store, run reasoner there.
    let sandbox = Arc::new(GraphStore::new());
    let triples = graph.all_triples()?;
    if !triples.is_empty() {
        let mut nt = String::with_capacity(triples.len() * 64);
        for (s, p, o) in &triples {
            nt.push_str(s);
            nt.push(' ');
            nt.push_str(p);
            nt.push(' ');
            nt.push_str(o);
            nt.push_str(" .\n");
        }
        sandbox.load_turtle(&nt, None)?;
    }
    let pre_count = sandbox.triple_count();
    let _ = Reasoner::run(&sandbox, profile, true)?;
    let post_count = sandbox.triple_count();
    let inferred = post_count.saturating_sub(pre_count);
    let post = ShaclValidator::validate(&sandbox, shapes_ttl)?;

    Ok(CoevolveReport {
        pre_reasoning: pre,
        post_reasoning: post,
        triples_inferred: inferred,
        profile: profile.to_string(),
    })
}

// ─── Direct dependency diagnostics (#33 follow-on) ─────────────────────────
//
// A direct shape-to-IRI index can explain overlap with a change list. It
// cannot prove the impact of a removal or an indirect OWL consequence.

/// One shape's parsed references — the classes and properties it depends on.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct ShapeDependencies {
    pub shape_iri: String,
    pub target_classes: BTreeSet<String>,
    pub path_properties: BTreeSet<String>,
    /// Classes referenced in `sh:class` constraints (object property ranges).
    pub class_constraints: BTreeSet<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct DependencyGraph {
    pub shapes: Vec<ShapeDependencies>,
    /// Document-wide reasons why dependency-based skipping is unsafe.
    /// An empty list is not a general completeness guarantee.
    pub conservative_reasons: BTreeSet<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct AffectedShapesReport {
    pub changed_iri_count: usize,
    pub total_shapes: usize,
    pub affected_shapes: Vec<String>,
    pub skipped_shapes: Vec<String>,
    pub requires_full_validation: bool,
    pub conservative_reasons: BTreeSet<String>,
}

/// Build the shape→dependencies map by SPARQL-querying the shapes Turtle.
/// `shapes_ttl` is loaded into a temporary graph so we don't touch the
/// caller's ontology.
pub fn build_dependency_graph(shapes_ttl: &str) -> anyhow::Result<DependencyGraph> {
    let scratch = Arc::new(GraphStore::new());
    if !shapes_ttl.trim().is_empty() {
        scratch.load_turtle(shapes_ttl, None)?;
    }

    // SPARQL bodies may contain variable predicates, nested queries, paths and
    // custom targets/validators. Do not pretend to extract all dependencies by
    // matching query text. Conservatively invalidate the whole document, even
    // when the executable constraint has no explicitly typed NodeShape owner.
    let mut conservative_reasons = BTreeSet::new();
    for (_, predicate, _) in scratch.all_triples()? {
        if matches!(
            predicate.as_str(),
            "<http://www.w3.org/ns/shacl#sparql>"
                | "<http://www.w3.org/ns/shacl#select>"
                | "<http://www.w3.org/ns/shacl#ask>"
        ) {
            conservative_reasons.insert("sparql_dependencies_not_extracted".to_string());
        }
    }

    // Find every NodeShape declaration + its referenced classes/paths.
    let q = r#"
        SELECT ?shape ?target ?path ?cls WHERE {
            ?shape a <http://www.w3.org/ns/shacl#NodeShape> .
            OPTIONAL { ?shape <http://www.w3.org/ns/shacl#targetClass> ?target }
            OPTIONAL {
                ?shape <http://www.w3.org/ns/shacl#property> ?prop .
                OPTIONAL { ?prop <http://www.w3.org/ns/shacl#path> ?path }
                OPTIONAL { ?prop <http://www.w3.org/ns/shacl#class> ?cls }
            }
        }
    "#;
    let js = scratch.sparql_select(q)?;
    let v: serde_json::Value = serde_json::from_str(&js).unwrap_or(serde_json::Value::Null);
    let rows = v["results"].as_array().cloned().unwrap_or_default();

    let mut map: BTreeMap<String, ShapeDependencies> = BTreeMap::new();
    for row in rows {
        let Some(shape) = row["shape"].as_str() else {
            continue;
        };
        let shape = shape.trim_matches(|c| c == '<' || c == '>').to_string();
        let entry = map.entry(shape.clone()).or_insert_with(|| ShapeDependencies {
            shape_iri: shape.clone(),
            target_classes: BTreeSet::new(),
            path_properties: BTreeSet::new(),
            class_constraints: BTreeSet::new(),
        });
        if let Some(t) = row["target"].as_str() {
            entry
                .target_classes
                .insert(t.trim_matches(|c| c == '<' || c == '>').to_string());
        }
        if let Some(p) = row["path"].as_str() {
            entry
                .path_properties
                .insert(p.trim_matches(|c| c == '<' || c == '>').to_string());
        }
        if let Some(c) = row["cls"].as_str() {
            entry
                .class_constraints
                .insert(c.trim_matches(|c| c == '<' || c == '>').to_string());
        }
    }
    Ok(DependencyGraph {
        shapes: map.into_values().collect(),
        conservative_reasons,
    })
}

/// Given a dependency graph + a set of changed IRIs, return the names of
/// shapes whose validity could plausibly have been affected.
pub fn affected_shapes(graph: &DependencyGraph, changed_iris: &[String]) -> AffectedShapesReport {
    let changed: BTreeSet<&str> = changed_iris.iter().map(|s| s.as_str()).collect();
    let requires_full_validation = !graph.conservative_reasons.is_empty();
    let mut affected: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    for sd in &graph.shapes {
        let touched = sd.target_classes.iter().any(|c| changed.contains(c.as_str()))
            || sd.path_properties.iter().any(|p| changed.contains(p.as_str()))
            || sd.class_constraints.iter().any(|c| changed.contains(c.as_str()));
        if touched || requires_full_validation {
            affected.push(sd.shape_iri.clone());
        } else {
            skipped.push(sd.shape_iri.clone());
        }
    }
    AffectedShapesReport {
        changed_iri_count: changed_iris.len(),
        total_shapes: graph.shapes.len(),
        affected_shapes: affected,
        skipped_shapes: skipped,
        requires_full_validation,
        conservative_reasons: graph.conservative_reasons.clone(),
    }
}

/// Full validation with a separate, advisory report of direct dependencies.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct IncrementalReport {
    pub affected: AffectedShapesReport,
    pub validation_for_affected: String,
    pub validation_scope: ValidationScope,
    pub complete: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ValidationScope {
    AllShapes,
    None,
}

impl IncrementalReport {
    fn without_verdict(changed_iri_count: usize, scope: ValidationScope, reason: &str) -> Self {
        Self {
            affected: AffectedShapesReport {
                changed_iri_count,
                ..Default::default()
            },
            validation_for_affected: json!({"conforms": null, "reason": reason}).to_string(),
            validation_scope: scope,
            complete: false,
            error: None,
            error_code: None,
        }
    }

    fn failed(changed_iri_count: usize, code: &str, message: impl Into<String>) -> Self {
        let mut report = Self::without_verdict(changed_iri_count, ValidationScope::AllShapes, code);
        report.error_code = Some(code.to_owned());
        report.error = Some(message.into());
        report
    }
}

fn shapes_empty(shapes_ttl: &str) -> anyhow::Result<bool> {
    use oxigraph::io::{RdfFormat, RdfParser};

    let first = RdfParser::from_format(RdfFormat::Turtle)
        .for_reader(shapes_ttl.as_bytes())
        .next()
        .transpose()?;
    Ok(first.is_none())
}

fn no_shapes(
    graph: &Arc<GraphStore>,
    changed_iri_count: usize,
) -> anyhow::Result<IncrementalReport> {
    crate::temporal::resolve(graph, &crate::temporal::ScopeRequest::Unscoped)?;
    Ok(IncrementalReport::without_verdict(
        changed_iri_count,
        ValidationScope::None,
        "no_shapes",
    ))
}

fn closure_complete(report: &serde_json::Value) -> bool {
    if report["profile_used"] == "owl-dl" {
        report["complete"] == true
    } else {
        report["fixpoint_reached"] == true
            && report["skipped_unserialisable"].as_u64().unwrap_or(0) == 0
    }
}

// The sandbox is owned by this call. Timing hooks are used by the MCP worker
// supervisor to identify the active phase if the process has to be stopped.
fn validate_snapshot(
    sandbox: &Arc<GraphStore>,
    shapes_ttl: &str,
    changed_iris: &[String],
    profile: &str,
    mut stage: impl FnMut(worker::Stage) -> anyhow::Result<()>,
) -> anyhow::Result<IncrementalReport> {
    let dependencies = build_dependency_graph(shapes_ttl)?;
    let mut affected = affected_shapes(&dependencies, changed_iris);
    affected.skipped_shapes.clear();
    stage(worker::Stage::Reasoning)?;
    let reasoning: serde_json::Value =
        serde_json::from_str(&Reasoner::run(sandbox, profile, true)?)?;
    if !closure_complete(&reasoning) {
        let mut report = IncrementalReport::failed(
            changed_iris.len(),
            "coevolve_incomplete",
            "The selected reasoner did not complete its materialized closure.",
        );
        report.affected = affected;
        return Ok(report);
    }

    stage(worker::Stage::Shacl)?;
    let validation = ShaclValidator::report_scoped(
        sandbox,
        shapes_ttl,
        &crate::temporal::ScopeRequest::Unscoped,
    )?;
    Ok(IncrementalReport {
        affected,
        validation_for_affected: validation.to_json_string(),
        validation_scope: ValidationScope::AllShapes,
        complete: validation.conforms().is_some(),
        error: None,
        error_code: None,
    })
}

/// In-process library entry point. The MCP server adds a bounded subprocess.
pub fn incremental_check(
    graph: &Arc<GraphStore>,
    shapes_ttl: &str,
    changed_iris: &[String],
    profile: &str,
) -> anyhow::Result<IncrementalReport> {
    if shapes_empty(shapes_ttl)? {
        return no_shapes(graph, changed_iris.len());
    }
    let sandbox = graph.with_read_transaction(GraphStore::transaction_copy)?;
    validate_snapshot(&sandbox, shapes_ttl, changed_iris, profile, |_| Ok(()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coevolve_returns_both_verdicts_and_inferred_count() {
        let graph = Arc::new(GraphStore::new());
        graph
            .load_turtle(
                r#"
                @prefix owl: <http://www.w3.org/2002/07/owl#> .
                @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
                @prefix ex: <http://ex.org/> .
                ex:Animal a owl:Class .
                ex:Cat a owl:Class ; rdfs:subClassOf ex:Animal .
                ex:tigger a ex:Cat .
            "#,
                None,
            )
            .unwrap();
        let shapes = r#"
            @prefix sh: <http://www.w3.org/ns/shacl#> .
            @prefix ex: <http://ex.org/> .
            ex:AnimalShape a sh:NodeShape ; sh:targetClass ex:Animal .
        "#;
        let report = coevolve_check(&graph, shapes, "owl-rl").unwrap();
        // Both verdicts are non-empty JSON.
        assert!(!report.pre_reasoning.is_empty());
        assert!(!report.post_reasoning.is_empty());
        assert_eq!(report.profile, "owl-rl");
        // The original graph is not mutated.
        let original_count = graph.triple_count();
        assert!(
            original_count <= 10,
            "original graph should be small; got {}",
            original_count
        );
    }

    #[test]
    fn coevolve_does_not_mutate_original_graph() {
        let graph = Arc::new(GraphStore::new());
        graph
            .load_turtle(
                r#"
                @prefix owl: <http://www.w3.org/2002/07/owl#> .
                @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
                @prefix ex: <http://ex.org/> .
                ex:Cat a owl:Class ; rdfs:subClassOf ex:Animal .
                ex:Animal a owl:Class .
                ex:tigger a ex:Cat .
            "#,
                None,
            )
            .unwrap();
        let pre = graph.triple_count();
        let shapes = "@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix ex: <http://ex.org/> . ex:S a sh:NodeShape ; sh:targetClass ex:Animal .";
        let _ = coevolve_check(&graph, shapes, "owl-rl").unwrap();
        let post = graph.triple_count();
        assert_eq!(pre, post, "original graph mutated by co-evolve check");
    }

    fn shapes_ttl() -> &'static str {
        r#"
            @prefix sh: <http://www.w3.org/ns/shacl#> .
            @prefix ex: <http://ex.org/> .
            ex:AnimalShape a sh:NodeShape ;
                sh:targetClass ex:Animal ;
                sh:property [ sh:path ex:hasName ; sh:minCount 1 ] .
            ex:VehicleShape a sh:NodeShape ;
                sh:targetClass ex:Vehicle ;
                sh:property [ sh:path ex:hasModel ; sh:minCount 1 ] .
        "#
    }

    #[test]
    fn build_dependency_graph_collects_target_class_and_path() {
        let dep = build_dependency_graph(shapes_ttl()).unwrap();
        assert_eq!(dep.shapes.len(), 2);
        // AnimalShape must have ex:Animal in target_classes + ex:hasName in path.
        let animal = dep
            .shapes
            .iter()
            .find(|s| s.shape_iri == "http://ex.org/AnimalShape")
            .expect("AnimalShape parsed");
        assert!(animal.target_classes.contains("http://ex.org/Animal"));
        assert!(animal.path_properties.contains("http://ex.org/hasName"));
    }

    #[test]
    fn affected_shapes_filters_by_changed_iris() {
        let dep = build_dependency_graph(shapes_ttl()).unwrap();
        // Change only ex:Animal — VehicleShape must be skipped.
        let r = affected_shapes(&dep, &["http://ex.org/Animal".to_string()]);
        assert_eq!(r.affected_shapes.len(), 1);
        assert!(r.affected_shapes[0].contains("AnimalShape"));
        assert_eq!(r.skipped_shapes.len(), 1);
        assert!(r.skipped_shapes[0].contains("VehicleShape"));
    }

    #[test]
    fn affected_shapes_triggers_on_path_property_too() {
        let dep = build_dependency_graph(shapes_ttl()).unwrap();
        // Change a property referenced in sh:path → its parent shape is affected.
        let r = affected_shapes(&dep, &["http://ex.org/hasModel".to_string()]);
        assert_eq!(r.affected_shapes.len(), 1);
        assert!(r.affected_shapes[0].contains("VehicleShape"));
    }

    #[test]
    fn affected_shapes_returns_empty_when_no_overlap() {
        let dep = build_dependency_graph(shapes_ttl()).unwrap();
        let r = affected_shapes(&dep, &["http://ex.org/Unrelated".to_string()]);
        assert!(r.affected_shapes.is_empty());
        assert_eq!(r.skipped_shapes.len(), 2);
    }

    #[test]
    fn empty_shapes_return_no_verdict() {
        let graph = Arc::new(GraphStore::new());
        let r = incremental_check(
            &graph,
            "# Empty shapes document",
            &["http://ex.org/Unrelated".to_string()],
            "owl-rl",
        )
        .unwrap();
        assert_eq!(r.validation_scope, ValidationScope::None);
        assert!(!r.complete);
        assert!(r.error.is_none());
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&r.validation_for_affected).unwrap(),
            json!({"conforms": null, "reason": "no_shapes"})
        );
    }

    #[test]
    fn temporal_guard_applies_with_and_without_shapes() {
        let version = r#"<urn:version> <https://open-ontologies.org/temporal#validFrom> "2026-01-01""#;
        for (statement, expected) in [
            (format!("{version} ."), "temporal scope not specified"),
            (format!("{version} <urn:metadata> ."), "temporal description out of reach"),
        ] {
            let graph = GraphStore::from_snapshot(&statement, []).unwrap();
            for shapes in ["", shapes_ttl()] {
                let err = incremental_check(&graph, shapes, &[], "owl-rl")
                    .expect_err("temporal scope must still be checked");
                assert!(err.to_string().contains(expected), "{err}");
            }
        }
    }

    #[test]
    fn direct_dependency_miss_cannot_hide_a_violation() {
        let graph = Arc::new(GraphStore::new());
        graph
            .load_turtle(
                r#"
            @prefix ex: <urn:test:> .
            @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
            ex:n ex:trigger "present" .
            ex:Child rdfs:subClassOf ex:Parent . ex:child a ex:Child .
        "#,
                None,
            )
            .unwrap();
        for (target, change) in [
            ("sh:targetSubjectsOf <urn:test:trigger>", "urn:test:trigger"),
            ("sh:targetClass <urn:test:Parent>", "urn:test:Child"),
        ] {
            let shapes = format!(
                r#"
                @prefix sh: <http://www.w3.org/ns/shacl#> .
                <urn:test:shape> a sh:NodeShape ; {target} ;
                    sh:property [ sh:path <urn:test:missing> ; sh:minCount 1 ] .
            "#
            );
            let r = incremental_check(&graph, &shapes, &[change.to_string()], "rdfs").unwrap();
            let v: serde_json::Value = serde_json::from_str(&r.validation_for_affected).unwrap();
            assert_eq!(r.validation_scope, ValidationScope::AllShapes);
            assert!(r.complete);
            assert!(r.affected.affected_shapes.is_empty());
            assert!(r.affected.skipped_shapes.is_empty());
            assert_eq!(v["conforms"], false);
            assert_eq!(v["violation_count"], 1);
        }
    }

    #[test]
    fn full_validation_labels_shapes_outside_direct_matches() {
        let graph = Arc::new(GraphStore::new());
        graph
            .load_turtle(
                r#"
            @prefix ex: <urn:test:> .
            ex:a a ex:A ; ex:required "present" .
            ex:b a ex:B .
        "#,
                None,
            )
            .unwrap();
        let shapes = r#"
            @prefix ex: <urn:test:> .
            @prefix sh: <http://www.w3.org/ns/shacl#> .
            ex:a_shape a sh:NodeShape ; sh:targetClass ex:A ;
                sh:property [ sh:path ex:required ; sh:minCount 1 ] .
            ex:b_shape a sh:NodeShape ; sh:targetClass ex:B ;
                sh:property [ sh:path ex:required ; sh:minCount 1 ] .
        "#;
        let r = incremental_check(&graph, shapes, &["urn:test:A".into()], "rdfs").unwrap();
        let v: serde_json::Value = serde_json::from_str(&r.validation_for_affected).unwrap();
        assert!(r.complete);
        assert_eq!(r.validation_scope, ValidationScope::AllShapes);
        assert_eq!(r.affected.affected_shapes, ["urn:test:a_shape"]);
        assert!(r.affected.skipped_shapes.is_empty());
        assert_eq!(v["violations"][0]["node_shape"], "urn:test:b_shape");
        assert_eq!(graph.triple_count(), 3);
    }

    #[test]
    fn completion_requires_the_selected_reasoners_coverage_flag() {
        assert!(closure_complete(
            &json!({"profile_used": "rdfs", "fixpoint_reached": true})
        ));
        assert!(!closure_complete(&json!({"fixpoint_reached": false})));
        assert!(!closure_complete(
            &json!({"fixpoint_reached": true, "skipped_unserialisable": 1})
        ));
        assert!(!closure_complete(
            &json!({"profile_used": "owl-dl", "complete": false})
        ));
    }

    #[test]
    fn sparql_dependencies_force_validation_for_unrelated_or_empty_delta() {
        let ttl = format!("{}\n<http://ex.org/AnimalShape> <http://www.w3.org/ns/shacl#sparql> [ <http://www.w3.org/ns/shacl#select> \"SELECT $this WHERE {{ $this <http://ex.org/token> ?v }}\" ] .", shapes_ttl());
        let dep = build_dependency_graph(&ttl).unwrap();
        assert!(dep.conservative_reasons.contains("sparql_dependencies_not_extracted"));
        for delta in [vec![], vec!["http://ex.org/token".to_string()]] {
            let report = affected_shapes(&dep, &delta);
            assert!(report.requires_full_validation);
            assert_eq!(report.affected_shapes.len(), 2);
            assert!(report.skipped_shapes.is_empty());
        }
    }

    #[test]
    fn executable_sparql_without_typed_node_shape_is_not_safe_to_skip() {
        for keyword in ["select", "ask", "sparql"] {
            let ttl = format!("<urn:validator> <http://www.w3.org/ns/shacl#{keyword}> \"query\" .");
            let dep = build_dependency_graph(&ttl).unwrap();
            assert!(dep.shapes.is_empty());
            assert!(affected_shapes(&dep, &[]).requires_full_validation);
        }
    }

    #[test]
    fn query_words_in_comments_or_literals_do_not_trigger_fallback() {
        let ttl = format!("{}\n# sh:sparql ignored\n<urn:note> <urn:text> \"sh:select sh:ask\" .", shapes_ttl());
        let dep = build_dependency_graph(&ttl).unwrap();
        assert!(dep.conservative_reasons.is_empty());
        assert!(!affected_shapes(&dep, &[]).requires_full_validation);
    }

    #[test]
    fn incremental_sparql_violation_is_not_skipped_for_unrelated_delta() {
        let graph = Arc::new(GraphStore::new());
        graph.load_turtle("<urn:focus> <urn:token> 1 .", None).unwrap();
        let shapes = r#"
            @prefix sh: <http://www.w3.org/ns/shacl#> .
            <urn:shape> a sh:NodeShape ; sh:targetNode <urn:focus> ;
                sh:sparql [ sh:select "SELECT $this WHERE { $this <urn:token> ?v }" ] .
        "#;
        let report = incremental_check(&graph, shapes, &["urn:unrelated".into()], "rdfs").unwrap();
        assert!(report.affected.requires_full_validation);
        let result: serde_json::Value = serde_json::from_str(&report.validation_for_affected).unwrap();
        assert_eq!(result["conforms"], false);
        assert_ne!(result["reason"], "no_affected_shapes");
    }

    #[test]
    fn incremental_untyped_sparql_document_does_not_return_skip_receipt() {
        let graph = Arc::new(GraphStore::new());
        let shapes = r#"<urn:validator> <http://www.w3.org/ns/shacl#ask> "ASK { ?s ?p ?o }" ."#;
        // A checker error is also an honest non-success for this unsupported
        // document; the dependency shortcut must never manufacture success.
        if let Ok(report) = incremental_check(&graph, shapes, &[], "rdfs") {
            assert!(report.affected.requires_full_validation);
            assert!(!report.validation_for_affected.contains("no_affected_shapes"));
        }
    }

    #[test]
    fn coevolve_records_profile_string() {
        let graph = Arc::new(GraphStore::new());
        graph
            .load_turtle("@prefix ex: <http://ex.org/> . ex:A a ex:B .", None)
            .unwrap();
        let report = coevolve_check(&graph, "", "rdfs").unwrap();
        assert_eq!(report.profile, "rdfs");
    }
}
