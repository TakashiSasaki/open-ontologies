// Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
package adapter

import (
	"context"
	"crypto/rand"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"time"
)

type draftInput struct {
	Contract         string            `json:"contract"`
	RequestID        string            `json:"request_id"`
	ExpectedRevision string            `json:"expected_revision,omitempty"`
	Title            string            `json:"title"`
	Description      string            `json:"description,omitempty"`
	SourceIRI        string            `json:"source_iri,omitempty"`
	Ontology         string            `json:"ontology_turtle"`
	Shapes           string            `json:"shapes_turtle,omitempty"`
	Examples         map[string]string `json:"examples,omitempty"`
}

type publishInput struct {
	Contract         string `json:"contract"`
	Version          string `json:"version"`
	RequestID        string `json:"request_id"`
	ExpectedRevision string `json:"expected_revision"`
}

type contractOperation struct {
	entry      contractEntry
	id, digest string
}

type contractReceipt struct {
	Contract  string `json:"contract"`
	Edition   string `json:"edition"`
	Status    string `json:"status"`
	Revision  string `json:"revision"`
	RequestID string `json:"request_id"`
	URL       string `json:"url"`
	replay    bool
}

func newContractRevision() (string, error) {
	var token [16]byte
	if _, err := rand.Read(token[:]); err != nil {
		return "", err
	}
	return hex.EncodeToString(token[:]), nil
}

func (c contractCatalog) operation(id, edition, requestID string, input any) contractOperation {
	status := "released"
	if edition == "draft" {
		status = "draft"
	}
	return contractOperation{entry: contractEntry{
		Contract: id, Edition: edition, Status: status, URL: c.entryURL(id, edition),
	}, id: requestID, digest: fmt.Sprintf("%x", sha256.Sum256(marshal(input)))}
}

func (o contractOperation) subject() string { return "<" + o.entry.URL + "#operation-" + o.id + ">" }

func (c contractCatalog) receipt(ctx context.Context, o contractOperation) (*contractReceipt, error) {
	revision, digest, err := c.operationRecord(ctx, o.entry.URL, o.id)
	if err != nil || revision == "" {
		return nil, err
	}
	if digest != o.digest {
		return nil, &contractFault{Code: "request_id_conflict", Message: "request_id already belongs to different input", RequestID: o.id}
	}
	return &contractReceipt{Contract: o.entry.Contract, Edition: o.entry.Edition, Status: o.entry.Status,
		Revision: revision, RequestID: o.id, URL: o.entry.URL}, nil
}

func (c contractCatalog) operationRecord(ctx context.Context, entry, id string) (string, string, error) {
	rows, err := c.selectRows(ctx, contractPrefixes+"SELECT ?revision ?digest WHERE { GRAPH "+c.catalogIRI()+
		" { <"+entry+"#operation-"+id+"> co:revision ?revision ; co:requestDigest ?digest } } LIMIT 2")
	if err != nil || len(rows) == 0 {
		return "", "", err
	}
	revision, digest := contractText(rows[0], "revision"), contractText(rows[0], "digest")
	if len(rows) != 1 || !contractRevision.MatchString(revision) || len(digest) != 64 {
		return "", "", errors.New("invalid contract operation record")
	}
	return revision, digest, nil
}

func (c contractCatalog) knownRevision(ctx context.Context, entry string) (string, error) {
	rows, err := c.selectRows(ctx, contractPrefixes+"SELECT ?revision WHERE { GRAPH "+c.catalogIRI()+
		" { <"+entry+"> co:revision ?revision } } LIMIT 2")
	if err != nil || len(rows) == 0 {
		return "", err
	}
	rev := contractText(rows[0], "revision")
	if len(rows) != 1 || !contractRevision.MatchString(rev) {
		return "", errors.New("invalid contract revision record")
	}
	return rev, nil
}

func contractExpected(c contractCatalog, entry, revision string) string {
	if revision == "" {
		return "FILTER NOT EXISTS { GRAPH " + c.catalogIRI() + " { <" + entry + "> co:revision ?existingRevision } } "
	}
	return "GRAPH " + c.catalogIRI() + " { <" + entry + "> co:revision " + rdfString(revision) + " } "
}

func contractMetadata(entry contractEntry) string {
	var b strings.Builder
	fmt.Fprintf(&b, "<%s> co:id %s ; co:edition %s ; co:status %s ; co:revision %s ; co:title %s ; co:description %s ; co:updated %s",
		entry.URL, rdfString(entry.Contract), rdfString(entry.Edition), rdfString(entry.Status), rdfString(entry.Revision),
		rdfString(entry.Title), rdfString(entry.Description), rdfString(entry.UpdatedAt))
	if entry.SourceIRI != "" {
		fmt.Fprintf(&b, " ; co:source <%s>", entry.SourceIRI)
	}
	if entry.DerivedFromRevision != "" {
		fmt.Fprintf(&b, " ; co:derivedFromRevision %s", rdfString(entry.DerivedFromRevision))
	}
	for _, part := range entry.Parts {
		fmt.Fprintf(&b, " ; co:part %s", rdfString(part.Name))
	}
	return b.String() + " . "
}

// Each clause after the receipt insert depends on this attempt's unique
// revision. A stale revision and a replay both become no-ops inside the store.
func (c contractCatalog) operationSPARQL(o contractOperation, condition string) (string, string) {
	match := "GRAPH " + c.catalogIRI() + " { " + o.subject() + " co:revision " + rdfString(o.entry.Revision) + " }"
	start := contractPrefixes + "INSERT { GRAPH " + c.catalogIRI() + " { " + o.subject() + " co:revision " +
		rdfString(o.entry.Revision) + " ; co:requestDigest " + rdfString(o.digest) + " } } WHERE { " +
		condition + " FILTER NOT EXISTS { GRAPH " + c.catalogIRI() + " { " + o.subject() + " co:revision ?recorded } } };\n"
	return start, match
}

func (a *Adapter) verifyContractUpdate(ctx context.Context, c contractCatalog, o contractOperation,
	query, draftURL, expected string) (*contractReceipt, error) {
	raw, transportErr := a.contractREST(ctx, "/api/update", query)
	var response struct {
		OK    bool   `json:"ok"`
		Error string `json:"error"`
	}
	if transportErr == nil {
		transportErr = json.Unmarshal(raw, &response)
	}
	// The native count is the net size delta. The receipt identifies this
	// operation even when deleting and inserting the same number of triples.
	readCtx, cancel := context.WithTimeout(context.WithoutCancel(ctx), 3*time.Second)
	defer cancel()
	record, err := c.receipt(readCtx, o)
	if err == nil && record != nil {
		record.replay = record.Revision != o.entry.Revision
		return record, nil
	}
	var fault *contractFault
	if errors.As(err, &fault) {
		return nil, fault
	}
	if transportErr != nil || err != nil || (!response.OK && response.Error == "") {
		return nil, &contractFault{Code: "write_outcome_unknown",
			Message: "write outcome could not be confirmed; look up this request_id before another mutation", RequestID: o.id}
	}
	if response.Error != "" {
		return nil, &contractFault{Code: "native_update_rejected", Message: "native engine rejected the contract update", RequestID: o.id}
	}
	if draftURL != o.entry.URL {
		rev, err := c.knownRevision(readCtx, o.entry.URL)
		if err == nil && rev != "" {
			return nil, &contractFault{Code: "version_exists", Message: "this released version already exists", CurrentRevision: rev, RequestID: o.id}
		}
	}
	current, err := c.knownRevision(readCtx, draftURL)
	if err != nil {
		return nil, &contractFault{Code: "write_outcome_unknown", Message: "cannot read the resulting revision", RequestID: o.id}
	}
	if current == expected {
		return nil, &contractFault{Code: "write_outcome_unknown", Message: "no receipt was recorded for the update", RequestID: o.id}
	}
	return nil, &contractFault{Code: "revision_conflict", Message: "draft revision has changed", CurrentRevision: current, RequestID: o.id}
}

func (a *Adapter) saveContractDraft(ctx context.Context, input draftInput) (*contractReceipt, error) {
	if !contractSlug.MatchString(input.Contract) || !contractRequestID.MatchString(input.RequestID) ||
		(input.ExpectedRevision != "" && !contractRevision.MatchString(input.ExpectedRevision)) {
		return nil, contractError("invalid_arguments", "invalid contract, request_id or expected_revision")
	}
	if strings.TrimSpace(input.Title) == "" || len(input.Title) > 240 || len(input.Description) > 4000 ||
		strings.TrimSpace(input.Ontology) == "" || len(input.Examples) > 8 {
		return nil, contractError("invalid_arguments", "provide a title, Turtle ontology and at most eight named examples")
	}
	if input.SourceIRI != "" {
		source, err := normalizeIRI(input.SourceIRI)
		if err != nil || source != "<"+input.SourceIRI+">" || len(input.SourceIRI) > 2048 ||
			strings.HasPrefix(strings.ToLower(input.SourceIRI), "file:") {
			return nil, contractError("invalid_arguments", "source_iri must be an absolute non-file IRI")
		}
	}
	documents := map[string]string{"ontology": input.Ontology}
	if input.Shapes != "" {
		documents["shapes"] = input.Shapes
	}
	for name, doc := range input.Examples {
		if !contractSlug.MatchString(name) || strings.TrimSpace(doc) == "" {
			return nil, contractError("invalid_arguments", "example names must be lowercase slugs and content must be Turtle")
		}
		documents["example-"+name] = doc
	}
	c := a.contractCatalog()
	o := c.operation(input.Contract, "draft", input.RequestID, input)
	if record, err := c.receipt(ctx, o); err != nil || record != nil {
		if record != nil {
			record.replay = true
		}
		return record, err
	}
	normalized, err := a.normalizeContractDocuments(ctx, documents)
	if err != nil {
		return nil, err
	}
	entry := &o.entry
	entry.Revision, err = newContractRevision()
	if err != nil {
		return nil, err
	}
	entry.Title, entry.Description, entry.SourceIRI = input.Title, input.Description, input.SourceIRI
	entry.UpdatedAt = time.Now().UTC().Format("2006-01-02T15:04:05.000000000Z")
	catalog := c.catalogIRI()
	entryTerm := "<" + entry.URL + ">"
	start, match := c.operationSPARQL(o, contractExpected(c, entry.URL, input.ExpectedRevision))
	var query strings.Builder
	query.WriteString(start)
	// Resolve old graph names from validated document names in this entry.
	// The prefix and name guard prevent a corrupted pointer targeting another graph.
	fmt.Fprintf(&query, "DELETE { GRAPH ?graph { ?s ?p ?o } } WHERE { %s GRAPH %s { %s co:part ?part } "+
		"FILTER(REGEX(STR(?part), \"^(ontology|shapes|example-[a-z][a-z0-9-]{0,62})$\")) "+
		"BIND(IRI(CONCAT(%s, STR(?part))) AS ?graph) GRAPH ?graph { ?s ?p ?o } };\n", match, catalog,
		entryTerm, rdfString(entry.URL+"#graph-"))
	fmt.Fprintf(&query, "DELETE { GRAPH %s { %s ?p ?o } } WHERE { %s GRAPH %s { %s ?p ?o } };\n",
		catalog, entryTerm, match, catalog, entryTerm)
	var graphs strings.Builder
	for _, doc := range normalized {
		entry.Parts = append(entry.Parts, contractPart{Name: doc.name})
		fmt.Fprintf(&graphs, "GRAPH %s {\n%s}\n", partGraph(entry.URL, doc.name), doc.turtle)
	}
	fmt.Fprintf(&query, "INSERT { GRAPH %s { %s }\n%s } WHERE { %s }", catalog, contractMetadata(*entry), graphs.String(), match)
	return a.verifyContractUpdate(ctx, c, o, query.String(), entry.URL, input.ExpectedRevision)
}

type contractDocument struct{ name, turtle string }

func (a *Adapter) normalizeContractDocuments(ctx context.Context, docs map[string]string) ([]contractDocument, error) {
	names := make([]string, 0, len(docs))
	size := 0
	for name, doc := range docs {
		names = append(names, name)
		size += len(doc)
	}
	if size > contractLimit {
		return nil, contractError("input_too_large", "contract Turtle exceeds the 384 KiB combined limit")
	}
	sort.Strings(names)
	out := make([]contractDocument, 0, len(names))
	_, err := a.withWorker(ctx, func(w *worker) (json.RawMessage, error) {
		path := filepath.Join(w.dir, "document.nt")
		var bytes, triples int
		for i, name := range names {
			if i > 0 {
				if _, err := w.checked("onto_clear", object{}); err != nil {
					return nil, err
				}
			}
			if _, err := w.checked("onto_load", object{"turtle": marshal(docs[name])}); err != nil {
				return nil, contractError("invalid_turtle", "could not parse Turtle for "+name)
			}
			if _, err := w.checked("onto_save", object{"path": marshal(path), "format": marshal("ntriples")}); err != nil {
				return nil, err
			}
			serialized, err := os.ReadFile(path)
			if err != nil {
				return nil, err
			}
			text, err := scopeContractBlankNodes(string(serialized), i)
			if err != nil {
				return nil, err
			}
			bytes += len(text)
			triples += strings.Count(text, "\n")
			if bytes > contractLimit || triples > contractRows {
				return nil, contractError("input_too_large", "parsed contract exceeds the 384 KiB / 3000 triple limit")
			}
			out = append(out, contractDocument{name: name, turtle: text})
		}
		return nil, nil
	})
	return out, err
}

// The parser has already produced N-Triples. Scope its blank-node labels to
// each input document before inserting several graphs in one SPARQL template.
func scopeContractBlankNodes(input string, index int) (string, error) {
	if err := checkInlineIRIs(input); err != nil {
		return "", err
	}
	ts, err := tokens(input)
	if err != nil {
		return "", err
	}
	ids := map[string]string{}
	var b strings.Builder
	pos := 0
	for _, t := range ts {
		if t.kind == "word" && strings.HasPrefix(t.text, "_:") {
			label, ok := ids[t.text]
			if !ok {
				label = fmt.Sprintf("_:doc%d_%d", index, len(ids))
				ids[t.text] = label
			}
			b.WriteString(input[pos:t.start])
			b.WriteString(label)
			pos = t.end
		}
	}
	b.WriteString(input[pos:])
	return b.String(), nil
}

func (a *Adapter) publishContract(ctx context.Context, input publishInput) (*contractReceipt, error) {
	if !contractSlug.MatchString(input.Contract) || !contractVersion.MatchString(input.Version) ||
		!contractRequestID.MatchString(input.RequestID) || !contractRevision.MatchString(input.ExpectedRevision) {
		return nil, contractError("invalid_arguments", "invalid contract, version, request_id or expected_revision")
	}
	c := a.contractCatalog()
	o := c.operation(input.Contract, input.Version, input.RequestID, input)
	if record, err := c.receipt(ctx, o); err != nil || record != nil {
		if record != nil {
			record.replay = true
		}
		return record, err
	}
	draft, err := c.entry(ctx, contractRef{Contract: input.Contract, Edition: "draft", Revision: input.ExpectedRevision})
	if err != nil {
		return nil, err
	}
	entry := &o.entry
	entry.Revision, err = newContractRevision()
	if err != nil {
		return nil, err
	}
	entry.Title, entry.Description, entry.SourceIRI, entry.Parts = draft.Title, draft.Description, draft.SourceIRI, draft.Parts
	entry.DerivedFromRevision = draft.Revision
	entry.UpdatedAt = time.Now().UTC().Format("2006-01-02T15:04:05.000000000Z")
	condition := contractExpected(c, entry.URL, "") + contractExpected(c, draft.URL, draft.Revision)
	start, match := c.operationSPARQL(o, condition)
	var graphPairs strings.Builder
	for _, part := range draft.Parts {
		fmt.Fprintf(&graphPairs, "(%s %s) ", partGraph(draft.URL, part.Name), partGraph(entry.URL, part.Name))
	}
	query := start + "INSERT { GRAPH ?destination { ?s ?p ?o } } WHERE { " + match +
		" VALUES (?source ?destination) { " + graphPairs.String() + " } GRAPH ?source { ?s ?p ?o } };\n" +
		"INSERT { GRAPH " + c.catalogIRI() + " { " + contractMetadata(*entry) + " } } WHERE { " + match + " }"
	return a.verifyContractUpdate(ctx, c, o, query, draft.URL, input.ExpectedRevision)
}
