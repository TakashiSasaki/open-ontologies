# Data contracts

Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)

Set `contracts_origin` in the MCP adapter config and `engine.contracts_origin`
in the public web config to the same operator-controlled HTTPS origin. Use
that origin for public contract and vocabulary paths. An absent setting leaves
the contract tools out of discovery. The [optional MCP profile](../deploy/contracts-profile.json)
exposes the workflow through the existing compatibility proxy. The public binary serves registered
contract reads through its existing read-only backend transport.

| MCP tool | Use |
| --- | --- |
| `onto_contract_save_draft` | Create a public draft or replace its exact `expected_revision`. Supply `contract`, `request_id`, `title` and `ontology_turtle`. Optional fields include `description`, `source_iri`, `shapes_turtle` and a map of up to eight named Turtle `examples`. |
| `onto_contract_publish` | Copy the selected draft `expected_revision` into a new `version` for the `contract`. Supply a `request_id`. Release IDs start with a digit. |
| `onto_contract_search` | Search `query` across `kind` `contract`, `term` or `all`. Filter by `status` `draft` or `released`, and paginate with `offset`. External default-graph terms report the source when the graph supplies `rdfs:isDefinedBy`. |
| `onto_contract_get` | Select a `contract` slug and optional `edition` and `revision`, or an exact `iri`. To retrieve Turtle use `part` `ontology`, `shapes` or `example-<name>`. |
| `onto_contract_compare` | Select explicit `old` and `new` contract editions. Compares ontology and shapes, and runs examples registered in either edition and optional inline `examples` against both. Results cover those samples and report skipped checks and missing focus nodes. |

Use slugs starting with a lowercase letter, made of lowercase letters,
digits and hyphens. New saves omit `expected_revision` and require an absent
draft. Later saves pass the current `revision`. An exact replay of a successful
request returns its receipt. To look up a lost response use `onto_contract_get`
with the `contract`, `edition` and the original `request_id`. The adapter reads a
receipt without retrying the update. Save and release operations update
metadata and the selected named graphs through one internal transaction. RDF
input is bounded to 384 KiB and 3,000 triples across the supplied documents.

The catalog stores the current draft and every published release. Default
edition lookup picks the latest release by publication timestamp, or the draft
when there are no releases. To reproduce a comparison or retrieve its exact
input, use a release edition or pass the returned draft revision while that
revision is current. A draft document link containing a stale revision returns
409. The publishing operation copies the selected draft, including its
examples and provenance, and treats the version as immutable.

New contract data is stored in named graphs, which global native reasoning
tools can see when operating over all graphs. Contract comparisons use only
the selected editions and examples in a disposable worker. Include dependency
declarations needed by your shapes in the selected vocabulary Turtle.
The comparison reports compatibility of the samples in scope.

Public routes under `/web-api/v1/` are `GET contracts`, `GET contract`
and `GET contract-rdf`. `contracts` accepts `q`, `status` and `offset`.
The detail routes accept `contract`, `edition` and `revision`. Add `part` for RDF
or `offset` and `term` for detail pagination and anchor lookup.
The site serves `/contracts/<slug>/<edition>` for specific editions and
`/vocab/<slug>#<term>` for term IRIs. A GET on `/vocab/<slug>` with
`Accept: text/turtle` retrieves the selected vocabulary graph.
