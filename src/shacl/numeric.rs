// SPDX-FileCopyrightText: 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
// SPDX-License-Identifier: MIT

use oxigraph::model::{Literal, NamedNode, Term};
use oxigraph::sparql::SparqlEvaluator;
use std::cmp::Ordering;

const XSD: &str = "http://www.w3.org/2001/XMLSchema#";
const COMPARE: &str = "https://open-ontologies.org/shacl#numericCompare";

pub(super) fn evaluator() -> SparqlEvaluator {
    SparqlEvaluator::new().with_custom_function(NamedNode::new_unchecked(COMPARE), compare)
}

pub(super) fn violation(left: &str, op: &str, right: &str) -> String {
    // STR and DATATYPE see the stored RDF term before the evaluator converts
    // it to its bounded numeric representation or erases a derived datatype.
    format!(
        "!COALESCE(<{COMPARE}>(STR({left}), DATATYPE({left}), STR({right}), DATATYPE({right}), \"{op}\"), {left} {op} {right}, false)"
    )
}

fn compare(terms: &[Term]) -> Option<Term> {
    let [Term::Literal(left), Term::NamedNode(left_type), Term::Literal(right), Term::NamedNode(right_type), Term::Literal(op)] = terms else {
        return None;
    };
    let left = Number::parse(left.value(), left_type.as_str())?;
    let right = Number::parse(right.value(), right_type.as_str())?;
    let ordering = left.compare(right);
    let satisfies = match op.value() {
        "<" => ordering.is_some_and(Ordering::is_lt),
        "<=" => ordering.is_some_and(Ordering::is_le),
        ">" => ordering.is_some_and(Ordering::is_gt),
        ">=" => ordering.is_some_and(Ordering::is_ge),
        _ => return None,
    };
    Some(Literal::from(satisfies).into())
}

enum Number<'a> {
    Exact(Decimal<'a>),
    Float(f32),
    Double(f64),
    Invalid,
}

impl<'a> Number<'a> {
    /// A recognized but invalid numeric literal yields a violation. Other
    /// datatypes use the ordinary SPARQL comparison.
    fn parse(value: &'a str, datatype: &str) -> Option<Self> {
        let exact = |fraction| Decimal::parse(value, fraction).map_or(Self::Invalid, Self::Exact);
        let signed = |allows: fn(&Decimal<'_>) -> bool| {
            Decimal::parse(value, false)
                .filter(allows)
                .map_or(Self::Invalid, Self::Exact)
        };
        let bounded = |min, max| {
            if value.parse::<i128>().is_ok_and(|n| (min..=max).contains(&n)) {
                exact(false)
            } else {
                Self::Invalid
            }
        };
        Some(match datatype.strip_prefix(XSD)? {
            "decimal" => exact(true),
            "integer" => exact(false),
            "positiveInteger" => signed(|d| !d.negative && !d.is_zero()),
            "nonNegativeInteger" => signed(|d| !d.negative),
            "negativeInteger" => signed(|d| d.negative),
            "nonPositiveInteger" => signed(|d| d.negative || d.is_zero()),
            "long" => bounded(i64::MIN.into(), i64::MAX.into()),
            "int" => bounded(i32::MIN.into(), i32::MAX.into()),
            "short" => bounded(i16::MIN.into(), i16::MAX.into()),
            "byte" => bounded(i8::MIN.into(), i8::MAX.into()),
            "unsignedLong" => bounded(0, u64::MAX.into()),
            "unsignedInt" => bounded(0, u32::MAX.into()),
            "unsignedShort" => bounded(0, u16::MAX.into()),
            "unsignedByte" => bounded(0, u8::MAX.into()),
            "float" if floating_lexical(value) => value.parse().map_or(Self::Invalid, Self::Float),
            "double" if floating_lexical(value) => value.parse().map_or(Self::Invalid, Self::Double),
            "float" | "double" => Self::Invalid,
            _ => return None,
        })
    }

    fn compare(self, other: Self) -> Option<Ordering> {
        // SPARQL promotes to double if either operand is double, and to
        // float if either is float. Integer and decimal comparisons stay exact.
        match (self, other) {
            (Self::Exact(a), Self::Exact(b)) => Some(a.compare(&b)),
            (Self::Double(a), b) => a.partial_cmp(&b.as_double()?),
            (a, Self::Double(b)) => a.as_double()?.partial_cmp(&b),
            (Self::Float(a), b) => a.partial_cmp(&b.as_float()?),
            (a, Self::Float(b)) => a.as_float()?.partial_cmp(&b),
            _ => None,
        }
    }

    fn as_double(self) -> Option<f64> {
        match self {
            Self::Exact(d) => d.lexical.parse().ok(),
            Self::Float(n) => Some(n.into()),
            Self::Double(n) => Some(n),
            Self::Invalid => None,
        }
    }

    fn as_float(self) -> Option<f32> {
        match self {
            Self::Exact(d) => d.lexical.parse().ok(),
            Self::Float(n) => Some(n),
            _ => None,
        }
    }
}

fn floating_lexical(value: &str) -> bool {
    matches!(value, "INF" | "+INF" | "-INF" | "NaN")
        || value.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b'e' | b'E'))
}

/// Canonical digit slices. This compares in linear time and does not allocate
/// space proportional to the magnitude or to the difference in decimal scale.
struct Decimal<'a> {
    lexical: &'a str,
    negative: bool,
    whole: &'a str,
    fraction: &'a str,
}

impl<'a> Decimal<'a> {
    fn parse(lexical: &'a str, allow_fraction: bool) -> Option<Self> {
        let unsigned = lexical.strip_prefix(['+', '-']).unwrap_or(lexical);
        let (whole, fraction) = match unsigned.split_once('.') {
            Some(parts) if allow_fraction => parts,
            Some(_) => return None,
            None => (unsigned, ""),
        };
        if (whole.is_empty() && fraction.is_empty())
            || !whole.bytes().chain(fraction.bytes()).all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let whole = whole.trim_start_matches('0');
        let fraction = fraction.trim_end_matches('0');
        let negative = lexical.starts_with('-') && !(whole.is_empty() && fraction.is_empty());
        Some(Self { lexical, negative, whole, fraction })
    }

    fn is_zero(&self) -> bool {
        self.whole.is_empty() && self.fraction.is_empty()
    }

    fn compare(&self, other: &Self) -> Ordering {
        if self.negative != other.negative {
            return other.negative.cmp(&self.negative);
        }
        // Removing trailing zeros makes lexicographic fractional comparison
        // equivalent to comparing the digits padded with zeros on the right.
        let magnitude = self.whole.len().cmp(&other.whole.len())
            .then_with(|| self.whole.cmp(other.whole))
            .then_with(|| self.fraction.cmp(other.fraction));
        if self.negative { magnitude.reverse() } else { magnitude }
    }
}
