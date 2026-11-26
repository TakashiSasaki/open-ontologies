// Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
package adapter

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"strings"
	"sync"
	"testing"
	"time"
)

type contractRoundTrip func(*http.Request) (*http.Response, error)

func (f contractRoundTrip) RoundTrip(r *http.Request) (*http.Response, error) { return f(r) }

func testContractEditions(t *testing.T, cfg Config) {
	ctx, cancel := context.WithTimeout(context.Background(), 40*time.Second)
	defer cancel()
	cfg.ContractsOrigin = "https://contracts.example.org"
	mcpConfig := cfg
	mcpConfig.BackendURL += "/mcp"
	a, err := New(mcpConfig, "contract-test")
	if err != nil {
		t.Fatal(err)
	}
	web, err := NewPublicWeb(PublicConfig{Engine: cfg, Graphs: []string{"default"}}, "contract-test")
	if err != nil {
		t.Fatal(err)
	}

	model := `@prefix run: <https://contracts.example.org/vocab/run#> .
@prefix prov: <http://www.w3.org/ns/prov#> .
@prefix owl: <http://www.w3.org/2002/07/owl#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
run:Run a owl:Class ; rdfs:label "実行"@ja ; rdfs:comment "Automated run"@en ;
  rdfs:subClassOf prov:Activity ; rdfs:seeAlso [ rdfs:label "ontology blank node" ] .`
	shapes := `@prefix run: <https://contracts.example.org/vocab/run#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix prov: <http://www.w3.org/ns/prov#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
run:RunShape a sh:NodeShape ; sh:targetClass run:Run ; sh:property run:Start .
run:Start a sh:PropertyShape ; sh:path prov:startedAtTime ; sh:datatype xsd:dateTime ; sh:maxCount 1 .`
	missing := `@prefix run: <https://contracts.example.org/vocab/run#> .
<urn:example:run> a run:Run .`
	input := draftInput{Contract: "run", Title: "実行の記録", Description: "Automation run contract",
		SourceIRI: "https://www.w3.org/TR/prov-o/", RequestID: "initial", Ontology: model, Shapes: shapes,
		Examples: map[string]string{"missing-start": missing}}
	first, err := a.saveContractDraft(ctx, input)
	if err != nil {
		t.Fatal(err)
	}
	if record, e := a.saveContractDraft(ctx, input); e != nil || record.Revision != first.Revision || !record.replay {
		t.Fatalf("idempotent save: %+v %v", record, e)
	}
	changed := input
	changed.Title = "different"
	if _, e := a.saveContractDraft(ctx, changed); faultCode(e) != "request_id_conflict" {
		t.Fatalf("reused key: %v", e)
	}
	if r := webRequest(web, "GET", "/web-api/v1/contracts?status=draft&q=Automation", ""); r.Code != 200 || !strings.Contains(r.Body.String(), first.Revision) {
		t.Fatalf("public draft: %d %s", r.Code, r.Body.String())
	}
	if r := webRequest(web, "GET", "/web-api/v1/contract?contract=run&edition=draft", ""); r.Code != 200 || !strings.Contains(r.Body.String(), "Automated run") {
		t.Fatalf("public detail: %d %s", r.Code, r.Body.String())
	}
	if r := webRequest(web, "POST", "/web-api/v1/contracts", ""); r.Code != 405 {
		t.Fatalf("public write accepted: %d", r.Code)
	}
	if r := webRequest(web, "GET", "/web-api/v1/contract-rdf?contract=run&edition=draft&part=ontology", ""); r.Code != 200 || !strings.HasPrefix(r.Header().Get("Content-Type"), "text/turtle") || !strings.Contains(r.Body.String(), "ontology blank node") {
		t.Fatalf("RDF retrieval: %d %s", r.Code, r.Body.String())
	}

	releaseRequest := publishInput{Contract: "run", Version: "1.0", RequestID: "publish-v1", ExpectedRevision: first.Revision}
	release, err := a.publishContract(ctx, releaseRequest)
	if err != nil {
		t.Fatal(err)
	}
	releaseRequest.RequestID = "publish-duplicate"
	if _, e := a.publishContract(ctx, releaseRequest); faultCode(e) != "version_exists" {
		t.Fatalf("release replacement: %v", e)
	}
	catalog := a.contractCatalog()
	released, err := catalog.entry(ctx, contractRef{Contract: "run"})
	if err != nil || released.Edition != "1.0" || released.DerivedFromRevision != first.Revision {
		t.Fatalf("latest released edition: %+v %v", released, err)
	}

	var revisions [2]*contractReceipt
	var failures [2]error
	var concurrent sync.WaitGroup
	for i, id := range []string{"edit-one", "edit-two"} {
		changing := input
		changing.RequestID = id
		changing.ExpectedRevision = first.Revision
		changing.Shapes += `
run:Start sh:minCount 1 .`
		changing.Examples = nil
		concurrent.Go(func() { revisions[i], failures[i] = a.saveContractDraft(ctx, changing) })
	}
	concurrent.Wait()
	var winner *contractReceipt
	for i, e := range failures {
		if e == nil && winner == nil {
			winner = revisions[i]
			continue
		}
		if faultCode(e) != "revision_conflict" {
			t.Fatalf("concurrent commit: %+v %v", revisions, failures)
		}
	}
	if winner == nil {
		t.Fatalf("no writer committed: %v", failures)
	}
	if r := webRequest(web, "GET", "/web-api/v1/contract-rdf?contract=run&edition=draft&part=ontology&revision="+first.Revision, ""); r.Code != 409 {
		t.Fatalf("stale draft retrieval: %d %s", r.Code, r.Body.String())
	}
	if r := webRequest(web, "GET", "/web-api/v1/contract-rdf?contract=run&edition=1.0&part=example-missing-start&revision="+release.Revision, ""); r.Code != 200 || !strings.Contains(r.Body.String(), "urn:example:run") {
		t.Fatalf("sealed example: %d %s", r.Code, r.Body.String())
	}
	if r := webRequest(web, "GET", "/web-api/v1/contract-rdf?contract=run&edition=draft&part=example-missing-start", ""); r.Code != 404 {
		t.Fatalf("removed draft part: %d", r.Code)
	}
	removed, err := a.contractSelect(ctx, `SELECT ?s WHERE { GRAPH <https://contracts.example.org/contracts/run/draft#graph-example-missing-start> { ?s ?p ?o } }`)
	if err != nil || len(removed) != 0 {
		t.Fatalf("removed example triples leaked: %v %v", removed, err)
	}
	defaultRows, err := a.contractSelect(ctx, `SELECT ?s WHERE { <https://contracts.example.org/vocab/run#Run> ?p ?s }`)
	if err != nil || len(defaultRows) != 0 {
		t.Fatalf("default graph changed: %v %v", defaultRows, err)
	}
	terms, _, err := catalog.terms(ctx, "Automated run", "draft", 0, nil, false)
	if err != nil || len(terms) != 1 || terms[0].Revision != winner.Revision {
		t.Fatalf("edition-aware term search: %+v %v", terms, err)
	}
	probe, err := catalog.get(ctx, contractGetInput{contractRef: contractRef{Edition: "1.0"}, IRI: "https://contracts.example.org/vocab/run#Run"})
	if err != nil || !strings.Contains(string(probe["terms"]), release.Revision) {
		t.Fatalf("exact term: %+v %v", probe, err)
	}

	comparison, err := a.compareContracts(ctx, contractCompareInput{Old: contractRef{Contract: "run", Edition: "1.0", Revision: release.Revision},
		New:      contractRef{Contract: "run", Edition: "draft", Revision: winner.Revision},
		Examples: map[string]string{"no-focus": "<urn:example:untyped> <urn:example:p> <urn:example:o> ."}})
	if err != nil {
		t.Fatal(err)
	}
	if string(comparison["old_accepts_new_rejects"]) != `["old/missing-start"]` ||
		string(comparison["complete"]) != "false" || !strings.Contains(string(comparison["samples"]), "no_focus_nodes") {
		t.Fatalf("compatibility report: %s", marshal(comparison))
	}

	lost := input
	lost.RequestID = "reply-lost"
	lost.ExpectedRevision = winner.Revision
	a.client.Transport = contractRoundTrip(func(r *http.Request) (*http.Response, error) {
		resp, e := http.DefaultTransport.RoundTrip(r)
		if e == nil && r.URL.Path == "/api/update" {
			_ = resp.Body.Close()
			return nil, errors.New("test dropped update response after commit")
		}
		return resp, e
	})
	committed, e := a.saveContractDraft(ctx, lost)
	if e != nil {
		t.Fatal(e)
	}
	recovered, e := catalog.get(ctx, contractGetInput{contractRef: contractRef{Contract: "run", Edition: "draft"}, RequestID: lost.RequestID})
	if e != nil || string(recovered["revision"]) != string(marshal(committed.Revision)) {
		t.Fatalf("receipt recovery: %+v %v", recovered, e)
	}
}

func faultCode(e error) string {
	var fault *contractFault
	if errors.As(e, &fault) {
		return fault.Code
	}
	return ""
}

func TestContractCatalogIsExplicitlyEnabled(t *testing.T) {
	raw, err := appendContractTools(json.RawMessage(`{"tools":[]}`))
	if err != nil {
		t.Fatal(err)
	}
	var out struct {
		Tools []object `json:"tools"`
	}
	if err := json.Unmarshal(raw, &out); err != nil || len(out.Tools) != 5 {
		t.Fatalf("contract catalog: %s %v", raw, err)
	}
	for _, bad := range []string{"http://example.org", "https://example.org/", "https://example.org?q=x", "https://example.org#x"} {
		if validContractOrigin(bad) {
			t.Errorf("accepted invalid canonical origin %s", bad)
		}
	}
}
