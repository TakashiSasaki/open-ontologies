// SPDX-FileCopyrightText: 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
// SPDX-License-Identifier: MIT

use open_ontologies::graph::GraphStore;
use open_ontologies::shacl::ShaclValidator;
use serde_json::Value;
use std::sync::Arc;

const PREFIXES: &str = "\
    @prefix ex: <http://example.org/> . \
    @prefix sh: <http://www.w3.org/ns/shacl#> . \
    @prefix xsd: <http://www.w3.org/2001/XMLSchema#> . ";

fn report(data: &str, shape: &str) -> Value {
    let graph = Arc::new(GraphStore::new());
    graph.load_turtle(&format!("{PREFIXES}{data}"), None).unwrap();
    serde_json::from_str(
        &ShaclValidator::validate(&graph, &format!("{PREFIXES}{shape}")).unwrap(),
    )
    .unwrap()
}

fn assert_bounds(value: &str, constraint: &str, expected: bool) {
    for shape in [
        format!("ex:S a sh:NodeShape ; sh:targetNode ex:s ; sh:property [ sh:path ex:p ; {constraint} ] ."),
        format!("ex:S a sh:NodeShape ; sh:targetObjectsOf ex:p ; {constraint} ."),
    ] {
        let result = report(&format!("ex:s ex:p {value} ."), &shape);
        assert_eq!(result["conforms"], expected, "{value} / {constraint} / {shape}: {result}");
        assert_eq!(result["violation_count"], usize::from(!expected), "{result}");
    }
}

#[test]
fn core_bounds_compare_integer_and_decimal_values_without_a_precision_limit() {
    for (value, constraint, conforms) in [
        ("9223372036854775807", "sh:minInclusive 9223372036854775807", true),
        ("9223372036854775808", "sh:minInclusive 0", true),
        ("9223372036854775808", "sh:maxInclusive 9223372036854775807", false),
        ("-9223372036854775808", "sh:minInclusive -9223372036854775808", true),
        ("-9223372036854775809", "sh:minInclusive -9223372036854775808", false),
        ("-9223372036854775809", "sh:maxExclusive -9223372036854775808", true),
        ("9223372036854775808", "sh:minExclusive 9223372036854775808", false),
        (r#""+0009223372036854775808"^^xsd:integer"#, "sh:maxInclusive 9223372036854775808", true),
        (r#""18446744073709551615"^^xsd:unsignedLong"#, "sh:minExclusive 9223372036854775808", true),
        ("999999999999999999999999999999999999999999999999999999999999999999", "sh:minExclusive 9223372036854775808", true),
        ("0.00000000000000000001", "sh:minExclusive 0", true),
        ("-0.00000000000000000002", "sh:maxExclusive -0.00000000000000000001", true),
        ("9223372036854775808.00000000000000000001", "sh:maxInclusive 9223372036854775808", false),
        (r#""-0.0000"^^xsd:decimal"#, "sh:minInclusive 0", true),
        (r#""0."^^xsd:decimal"#, "sh:maxExclusive 0", false),
    ] {
        assert_bounds(value, constraint, conforms);
    }
}

#[test]
fn numeric_comparisons_keep_sparql_promotion_and_report_incomparable_values() {
    for (value, constraint, conforms) in [
        ("16777217", r#"sh:maxInclusive "16777216"^^xsd:float"#, true),
        ("9223372036854775809", r#"sh:maxInclusive "9223372036854775808"^^xsd:double"#, true),
        (r#""0.1"^^xsd:float"#, r#"sh:maxInclusive "0.1"^^xsd:double"#, false),
        (r#""INF"^^xsd:double"#, "sh:minExclusive 9223372036854775808", true),
        (r#""NaN"^^xsd:double"#, "sh:minInclusive 0", false),
        (r#""256"^^xsd:unsignedByte"#, "sh:minInclusive 0", false),
        ("0", r#"sh:maxInclusive "-1"^^xsd:nonNegativeInteger"#, false),
        (r#""NaN"^^xsd:integer"#, "sh:minInclusive 0", false),
        (r#""9223372036854775808""#, "sh:minInclusive 0", false),
        (r#""beta""#, r#"sh:minExclusive "alpha""#, true),
    ] {
        assert_bounds(value, constraint, conforms);
    }
}

#[test]
fn property_pairs_compare_large_values_and_report_an_incomparable_pair() {
    for (constraint, high, conforms) in [
        ("sh:lessThan", "9223372036854775808.00000000000000000001", true),
        ("sh:lessThanOrEquals", "9223372036854775808", true),
        ("sh:lessThan", "9223372036854775808", false),
        ("sh:lessThan", r#""9223372036854775809""#, false),
    ] {
        let result = report(
            &format!("ex:s ex:low 9223372036854775808 ; ex:high {high} ."),
            &format!(
                "ex:S a sh:NodeShape ; sh:targetNode ex:s ; \
                 sh:property [ sh:path ex:low ; {constraint} ex:high ] ."
            ),
        );
        assert_eq!(result["conforms"], conforms, "{constraint} / {high}: {result}");
        assert_eq!(result["violation_count"], usize::from(!conforms), "{result}");
    }
}
