// SPDX-FileCopyrightText: 2026 Fabio Rovai
// SPDX-License-Identifier: MIT

use open_ontologies::tableaux::{Concept, DlReasoner};
use open_ontologies::{graph::GraphStore, reason::Reasoner};
use std::sync::Arc;

#[test]
fn negating_the_largest_representable_max_cardinality_does_not_wrap() {
    let max = Concept::MaxCard(1, u32::MAX, Box::new(Concept::Top));
    assert_eq!(
        max.negate(),
        Concept::MinCard(1, u32::MAX, Box::new(Concept::Top)),
        "the complement needs one more successor; saturating preserves an unrepresentable-large requirement instead of wrapping to zero"
    );
}

#[test]
fn reasoning_with_max_cardinality_stays_incomplete_instead_of_panicking() {
    open_ontologies::runtime::set_tableaux_test_timeout_ms(0);
    open_ontologies::runtime::set_classify_timeout_ms(0);
    let store = Arc::new(GraphStore::new());
    store
        .load_turtle(
            r#"
            @prefix : <http://example.org/> .
            @prefix owl: <http://www.w3.org/2002/07/owl#> .
            @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
            @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
            :r a owl:ObjectProperty .
            :A a owl:Class ; owl:equivalentClass [ a owl:Restriction ;
                owl:onProperty :r ;
                owl:maxCardinality "4294967295"^^xsd:nonNegativeInteger ] .
            :B a owl:Class .
            "#,
            None,
        )
        .unwrap();

    let result = Reasoner::run(&store, "owl-dl", false).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&result).unwrap();
    assert_eq!(parsed["algorithm"], "tableaux");
    assert_eq!(
        parsed["complete"], false,
        "the minimum above the representable max threshold must reach a resource bound, not wrap to zero: {parsed}"
    );
}

#[test]
fn double_complement_of_max_cardinality_preserves_exact_bound() {
    open_ontologies::runtime::set_tableaux_test_timeout_ms(0);
    open_ontologies::runtime::set_classify_timeout_ms(0);

    // Double negation alone cancels back to MaxCard(u32::MAX) with no overflow.
    let store_complete = Arc::new(GraphStore::new());
    store_complete
        .load_turtle(
            r#"
            @prefix : <http://example.org/> .
            @prefix owl: <http://www.w3.org/2002/07/owl#> .
            @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
            @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
            :r a owl:ObjectProperty .
            :Sub a owl:Class ;
                rdfs:subClassOf [
                    a owl:Class ;
                    owl:complementOf [
                        a owl:Class ;
                        owl:complementOf [
                            a owl:Restriction ;
                            owl:onProperty :r ;
                            owl:maxCardinality "4294967295"^^xsd:nonNegativeInteger
                        ]
                    ]
                ] .
            "#,
            None,
        )
        .unwrap();
    let complete_res: serde_json::Value =
        serde_json::from_str(&Reasoner::run(&store_complete, "owl-dl", false).unwrap()).unwrap();
    assert_eq!(complete_res["complete"], true, "{complete_res}");
    assert_eq!(complete_res["consistent"], true, "{complete_res}");
    assert_eq!(complete_res["unsatisfiable_classes"], serde_json::json!([]), "{complete_res}");

    // Combining >=u32::MAX and ¬¬(<=u32::MAX) must NOT trigger a false clash
    // from double-negation lowering u32::MAX to u32::MAX - 1.
    let store_clash = Arc::new(GraphStore::new());
    store_clash
        .load_turtle(
            r#"
            @prefix : <http://example.org/> .
            @prefix owl: <http://www.w3.org/2002/07/owl#> .
            @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
            @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
            :r a owl:ObjectProperty .
            :Probe a owl:Class ;
                rdfs:subClassOf
                    [ a owl:Restriction ;
                      owl:onProperty :r ;
                      owl:minCardinality "4294967295"^^xsd:nonNegativeInteger ] ,
                    [ a owl:Class ;
                      owl:complementOf [
                          a owl:Class ;
                          owl:complementOf [
                              a owl:Restriction ;
                              owl:onProperty :r ;
                              owl:maxCardinality "4294967295"^^xsd:nonNegativeInteger
                          ]
                      ] ] .
            "#,
            None,
        )
        .unwrap();
    let clash_res: serde_json::Value =
        serde_json::from_str(&Reasoner::run(&store_clash, "owl-dl", false).unwrap()).unwrap();
    let unsat = clash_res["unsatisfiable_classes"].as_array().unwrap();
    assert!(
        !unsat.iter().any(|v| v.as_str() == Some("<http://example.org/Probe>")),
        "double-complement of <=u32::MAX must not collapse to <=u32::MAX-1 and falsely refute Probe: {clash_res}"
    );
}

#[test]
fn single_complement_of_u32_max_cardinality_degrades_to_unknown_without_false_subsumption() {
    open_ontologies::runtime::set_tableaux_test_timeout_ms(0);
    open_ontologies::runtime::set_classify_timeout_ms(0);
    let store = Arc::new(GraphStore::new());
    store
        .load_turtle(
            r#"
            @prefix : <http://example.org/> .
            @prefix owl: <http://www.w3.org/2002/07/owl#> .
            @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
            @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
            :r a owl:ObjectProperty .
            :AtLeastMax a owl:Class ;
                rdfs:subClassOf [
                    a owl:Restriction ;
                    owl:onProperty :r ;
                    owl:minCardinality "4294967295"^^xsd:nonNegativeInteger
                ] .
            :AboveMax a owl:Class ;
                owl:equivalentClass [
                    a owl:Class ;
                    owl:complementOf [
                        a owl:Restriction ;
                        owl:onProperty :r ;
                        owl:maxCardinality "4294967295"^^xsd:nonNegativeInteger
                    ]
                ] .
            "#,
            None,
        )
        .unwrap();

    let result = Reasoner::run(&store, "owl-dl", false).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&result).unwrap();
    assert_eq!(parsed["complete"], false, "{parsed}");
    assert!(parsed["consistent"].is_null(), "{parsed}");
    let classification = parsed["classification"].as_array().unwrap();
    let has_false_subsumption = classification.iter().any(|entry| {
        entry["class"].as_str() == Some("<http://example.org/AtLeastMax>")
            && entry["superclasses"]
                .as_array()
                .is_some_and(|supers| {
                    supers.iter().any(|s| s.as_str() == Some("<http://example.org/AboveMax>"))
                })
    });
    assert!(
        !has_false_subsumption,
        "negated MaxCard(u32::MAX) must never produce false subsumption AtLeastMax <= AboveMax: {parsed}"
    );

    let check: serde_json::Value = serde_json::from_str(
        &DlReasoner::check_subsumption(
            &store,
            "http://example.org/AtLeastMax",
            "http://example.org/AboveMax",
        )
        .unwrap(),
    )
    .unwrap();
    assert!(check["subsumed"].is_null(), "{check}");
    assert_eq!(check["complete"], false, "{check}");
    assert_eq!(check["reason"], "unrepresentable_cardinality", "{check}");
}
