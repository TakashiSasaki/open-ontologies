// Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
package adapter

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"net/url"
	"regexp"
	"strconv"
	"strings"
)

const contractLimit = 384 << 10
const contractRows = 3000
const contractPage = 25
const contractPrefixes = "PREFIX co: <urn:open-ontologies:contracts:v1:>\n"

var contractSlug = regexp.MustCompile("^[a-z][a-z0-9-]{0,62}$")
var contractVersion = regexp.MustCompile("^[0-9][a-zA-Z0-9.-]{0,62}$")
var contractRequestID = regexp.MustCompile("^[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}$")
var contractRevision = regexp.MustCompile("^[0-9a-f]{32}$")

type contractFault struct {
	Code            string
	Message         string
	CurrentRevision string
	RequestID       string
}

func (f *contractFault) Error() string { return f.Message }

func contractError(code, message string) *contractFault {
	return &contractFault{Code: code, Message: message}
}

type contractSelect func(context.Context, string) ([]map[string]string, error)

type contractCatalog struct {
	origin     string
	selectRows contractSelect
}

type contractRef struct {
	Contract string `json:"contract"`
	Edition  string `json:"edition,omitempty"`
	Revision string `json:"revision,omitempty"`
}

type contractEntry struct {
	Contract            string         `json:"contract"`
	IRI                 string         `json:"iri"`
	Edition             string         `json:"edition"`
	Status              string         `json:"status"`
	Revision            string         `json:"revision"`
	Title               string         `json:"title"`
	Description         string         `json:"description,omitempty"`
	SourceIRI           string         `json:"source_iri,omitempty"`
	DerivedFromRevision string         `json:"derived_from_revision,omitempty"`
	UpdatedAt           string         `json:"updated_at"`
	URL                 string         `json:"url"`
	VocabularyIRI       string         `json:"vocabulary_iri"`
	VocabularyURL       string         `json:"vocabulary_url"`
	Parts               []contractPart `json:"parts,omitempty"`
}

type contractPart struct {
	Name string `json:"name"`
	URL  string `json:"url"`
}

type contractTerm struct {
	IRI         string `json:"iri"`
	Label       string `json:"label,omitempty"`
	Definition  string `json:"definition,omitempty"`
	SourceIRI   string `json:"source_iri,omitempty"`
	Contract    string `json:"contract,omitempty"`
	Edition     string `json:"edition,omitempty"`
	Status      string `json:"status,omitempty"`
	Revision    string `json:"revision,omitempty"`
	ContractURL string `json:"contract_url,omitempty"`
}

func validContractOrigin(origin string) bool {
	if origin == "" {
		return true
	}
	u, err := url.Parse(origin)
	if err != nil || u.Scheme != "https" || u.Hostname() == "" || u.User != nil ||
		u.Path != "" || u.RawQuery != "" || u.Fragment != "" || u.ForceQuery {
		return false
	}
	iri, err := normalizeIRI(origin)
	return err == nil && iri == "<"+origin+">" && !strings.ContainsAny(origin, "?#")
}

func (c contractCatalog) catalogIRI() string           { return "<" + c.origin + "/contracts#catalog>" }
func (c contractCatalog) contractURL(id string) string { return c.origin + "/contracts/" + id }
func (c contractCatalog) entryURL(id, edition string) string {
	return c.contractURL(id) + "/" + edition
}
func (c contractCatalog) vocabularyURL(id string) string { return c.origin + "/vocab/" + id }
func partGraph(entry, name string) string                { return "<" + entry + "#graph-" + name + ">" }

func validContractPart(part string) bool {
	return part == "ontology" || part == "shapes" ||
		(strings.HasPrefix(part, "example-") && contractSlug.MatchString(strings.TrimPrefix(part, "example-")))
}

func (r contractRef) validate() error {
	if !contractSlug.MatchString(r.Contract) {
		return contractError("invalid_arguments", "contract must be a lowercase slug starting with a letter")
	}
	if r.Edition != "" && r.Edition != "draft" && !contractVersion.MatchString(r.Edition) {
		return contractError("invalid_arguments", "edition must be draft or a version starting with a digit")
	}
	if r.Revision != "" && !contractRevision.MatchString(r.Revision) {
		return contractError("invalid_arguments", "invalid revision")
	}
	return nil
}

func (a *Adapter) contractCatalog() contractCatalog {
	return contractCatalog{origin: a.cfg.ContractsOrigin, selectRows: a.contractSelect}
}

// REST reads go directly to the loopback store, without activating a file-cache
// slot. The public service uses its existing read-only transport.
func (a *Adapter) contractREST(ctx context.Context, path, query string) ([]byte, error) {
	endpoint, err := url.Parse(a.cfg.BackendURL)
	if err != nil {
		return nil, err
	}
	endpoint.Path, endpoint.RawPath = path, ""
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, endpoint.String(),
		bytes.NewReader(marshal(map[string]string{"query": query})))
	if err != nil {
		return nil, err
	}
	req.Header.Set("Content-Type", "application/json")
	res, err := a.client.Do(req)
	if err != nil {
		return nil, err
	}
	defer res.Body.Close()
	if res.StatusCode != http.StatusOK {
		return nil, fmt.Errorf("native contract request returned HTTP %d", res.StatusCode)
	}
	return readBounded(res.Body, maxResponse)
}

func (a *Adapter) contractSelect(ctx context.Context, query string) ([]map[string]string, error) {
	raw, err := a.contractREST(ctx, "/api/query", query)
	if err != nil {
		return nil, err
	}
	var response struct {
		Results []map[string]string `json:"results"`
	}
	if err := json.Unmarshal(raw, &response); err != nil || response.Results == nil {
		return nil, errors.New("cannot read the contract graph")
	}
	return response.Results, nil
}

func contractText(row map[string]string, key string) string {
	var text string
	_ = json.Unmarshal([]byte(row[key]), &text)
	return text
}

func (c contractCatalog) rowEntry(row map[string]string) (contractEntry, error) {
	id, edition := contractText(row, "id"), contractText(row, "edition")
	revision, status := contractText(row, "revision"), contractText(row, "status")
	entryURL := c.entryURL(id, edition)
	if !(contractSlug.MatchString(id) && contractRevision.MatchString(revision) &&
		((edition == "draft" && status == "draft") || (contractVersion.MatchString(edition) && status == "released")) &&
		row["entry"] == "<"+entryURL+">") {
		return contractEntry{}, errors.New("invalid contract catalog record")
	}
	source := bare(row["source"])
	if source != "" {
		iri, err := normalizeIRI(source)
		if err != nil || iri != row["source"] {
			return contractEntry{}, errors.New("invalid contract source IRI")
		}
	}
	return contractEntry{Contract: id, IRI: c.contractURL(id), Edition: edition, Status: status,
		Revision: revision, Title: contractText(row, "title"), Description: contractText(row, "description"),
		SourceIRI: source, DerivedFromRevision: contractText(row, "derived"),
		UpdatedAt: contractText(row, "updated"), URL: entryURL,
		VocabularyIRI: c.vocabularyURL(id) + "#", VocabularyURL: c.vocabularyURL(id)}, nil
}

const contractEntryFields = `
?entry co:id ?id ; co:edition ?edition ; co:status ?status ; co:revision ?revision ;
  co:title ?title ; co:description ?description ; co:updated ?updated .
OPTIONAL { ?entry co:source ?source }
OPTIONAL { ?entry co:derivedFromRevision ?derived }
`

const contractEntrySelect = "SELECT ?entry ?id ?edition ?status ?revision ?title ?description ?updated ?source ?derived WHERE { "

func (c contractCatalog) entry(ctx context.Context, ref contractRef) (contractEntry, error) {
	if err := ref.validate(); err != nil {
		return contractEntry{}, err
	}
	condition := "FILTER(?id=" + rdfString(ref.Contract) + ")"
	if ref.Edition != "" {
		condition = "VALUES ?entry { <" + c.entryURL(ref.Contract, ref.Edition) + "> }"
	}
	query := contractPrefixes + contractEntrySelect + condition + " GRAPH " + c.catalogIRI() + " {" + contractEntryFields +
		"} } ORDER BY DESC(?status) DESC(?updated) DESC(?edition) LIMIT 1"
	rows, err := c.selectRows(ctx, query)
	if err != nil {
		return contractEntry{}, err
	}
	if len(rows) == 0 {
		return contractEntry{}, contractError("not_found", "contract edition not found")
	}
	entry, err := c.rowEntry(rows[0])
	if err != nil {
		return contractEntry{}, err
	}
	if ref.Revision != "" && entry.Revision != ref.Revision {
		return contractEntry{}, &contractFault{Code: "revision_conflict", Message: "contract revision has changed", CurrentRevision: entry.Revision}
	}
	if err := c.readParts(ctx, &entry); err != nil {
		return contractEntry{}, err
	}
	return entry, nil
}

func (c contractCatalog) readParts(ctx context.Context, entry *contractEntry) error {
	query := contractPrefixes + "SELECT ?part WHERE { GRAPH " + c.catalogIRI() + " { <" + entry.URL +
		"> co:revision " + rdfString(entry.Revision) + " ; co:part ?part . } } ORDER BY ?part LIMIT 11"
	rows, err := c.selectRows(ctx, query)
	if err != nil {
		return err
	}
	if len(rows) == 0 {
		return contractError("revision_conflict", "contract revision changed during the read")
	}
	if len(rows) > 10 {
		return errors.New("contract has too many documents")
	}
	for _, row := range rows {
		name := contractText(row, "part")
		if !validContractPart(name) {
			return errors.New("invalid contract document name in catalog")
		}
		values := url.Values{"contract": {entry.Contract}, "edition": {entry.Edition}, "revision": {entry.Revision}, "part": {name}}
		entry.Parts = append(entry.Parts, contractPart{Name: name, URL: c.origin + "/web-api/v1/contract-rdf?" + values.Encode()})
	}
	return nil
}

func (c contractCatalog) document(ctx context.Context, entry contractEntry, part string) (string, error) {
	if !validContractPart(part) {
		return "", contractError("invalid_arguments", "invalid contract document name")
	}
	found := false
	for _, doc := range entry.Parts {
		if doc.Name == part {
			found = true
			break
		}
	}
	if !found {
		return "", contractError("not_found", "contract document not found")
	}
	query := contractPrefixes + "SELECT ?s ?p ?o WHERE { GRAPH " + c.catalogIRI() + " { <" + entry.URL + "> co:revision " +
		rdfString(entry.Revision) + " ; co:part " + rdfString(part) + " . } OPTIONAL { GRAPH " +
		partGraph(entry.URL, part) + " { ?s ?p ?o } } } ORDER BY ?s ?p ?o LIMIT " + strconv.Itoa(contractRows+1)
	rows, err := c.selectRows(ctx, query)
	if err != nil {
		return "", err
	}
	if len(rows) == 0 {
		return "", contractError("revision_conflict", "contract revision changed during the read")
	}
	if len(rows) > contractRows {
		return "", contractError("output_limit", "contract document exceeds triple limit")
	}
	var output strings.Builder
	for _, row := range rows {
		if row["s"] != "" {
			fmt.Fprintf(&output, "%s %s %s .\n", row["s"], row["p"], row["o"])
		}
	}
	if output.Len() > contractLimit {
		return "", contractError("output_limit", "contract document exceeds size limit")
	}
	return output.String(), nil
}

func validContractSearch(q, status string, offset int) error {
	if len(q) > 512 || offset < 0 || offset > 10000 {
		return contractError("invalid_arguments", "query must be at most 512 bytes and offset between 0 and 10000")
	}
	if status != "" && status != "draft" && status != "released" {
		return contractError("invalid_arguments", "status must be draft or released")
	}
	return nil
}

func (c contractCatalog) list(ctx context.Context, q, status string, offset int) ([]contractEntry, bool, error) {
	if err := validContractSearch(q, status, offset); err != nil {
		return nil, false, err
	}
	query := contractPrefixes + contractEntrySelect + "GRAPH " + c.catalogIRI() + " {" + contractEntryFields +
		"} FILTER(STRSTARTS(STR(?entry), " + rdfString(c.origin+"/contracts/") + ")) "
	if status != "" {
		query += "FILTER(?status=" + rdfString(status) + ") "
	}
	if q != "" {
		query += "FILTER(CONTAINS(LCASE(CONCAT(?id,\" \",?title,\" \",?description,\" \",STR(?entry))),LCASE(" + rdfString(q) + "))) "
	}
	query += "} ORDER BY DESC(?updated) ?entry LIMIT " + strconv.Itoa(contractPage+1) + " OFFSET " + strconv.Itoa(offset)
	rows, err := c.selectRows(ctx, query)
	if err != nil {
		return nil, false, err
	}
	out := make([]contractEntry, 0, min(len(rows), contractPage))
	for _, row := range rows[:min(len(rows), contractPage)] {
		entry, err := c.rowEntry(row)
		if err != nil {
			return nil, false, err
		}
		out = append(out, entry)
	}
	return out, len(rows) > contractPage, nil
}

const contractTermValues = `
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
`

// Search declared terms in the default graph and the registered editions. Keep
// the edition with the result when more than one graph describes the same IRI.
func (c contractCatalog) terms(ctx context.Context, q, status string, offset int, entry *contractEntry, exactIRI bool) ([]contractTerm, bool, error) {
	if err := validContractSearch(q, status, offset); err != nil {
		return nil, false, err
	}
	pattern := contractTermValues
	if q != "" {
		if exactIRI {
			iri, err := normalizeIRI(q)
			if err != nil || iri != "<"+q+">" {
				return nil, false, contractError("invalid_arguments", "iri must be absolute")
			}
			pattern = "VALUES ?s { " + iri + " } " + pattern
		} else {
			pattern += "FILTER(CONTAINS(LCASE(CONCAT(STR(?s),\" \",COALESCE(STR(?lv),\"\"),\" \",COALESCE(STR(?dv),\"\"))),LCASE(" + rdfString(q) + "))) "
		}
	} else if entry == nil {
		return nil, false, contractError("invalid_arguments", "term search requires a query")
	}
	contractScope := "?entry co:id ?id ; co:edition ?edition ; co:status ?status ; co:revision ?revision ; co:part \"ontology\" ."
	extra := "FILTER(STRSTARTS(STR(?entry)," + rdfString(c.origin+"/contracts/") + ")) "
	if entry != nil {
		extra = "VALUES ?entry { <" + entry.URL + "> } FILTER(?revision=" + rdfString(entry.Revision) + ") "
	} else if status != "" {
		extra += "FILTER(?status=" + rdfString(status) + ") "
	}
	branch := "{ GRAPH " + c.catalogIRI() + " { " + contractScope + " } " + extra +
		" BIND(IRI(CONCAT(STR(?entry),\"#graph-ontology\")) AS ?graph) GRAPH ?graph { ?s ?termProperty ?termValue . FILTER(isIRI(?s)) " + pattern + " } }"
	if entry == nil && status == "" {
		branch = "{ " + publicDeclarations + pattern + " } UNION " + branch
	}
	query := contractPrefixes + "SELECT ?s ?entry ?id ?edition ?status ?revision (MIN(?labelValue) AS ?label) " +
		"(MIN(?descriptionValue) AS ?definition) (MIN(STR(?defined)) AS ?source) WHERE { " + branch + " } " +
		"GROUP BY ?s ?entry ?id ?edition ?status ?revision ORDER BY ?s ?entry LIMIT " +
		strconv.Itoa(contractPage+1) + " OFFSET " + strconv.Itoa(offset)
	rows, err := c.selectRows(ctx, query)
	if err != nil {
		return nil, false, err
	}
	if entry != nil && len(rows) == 0 {
		// Verify the revision when an empty list could also mean it was replaced.
		copy := *entry
		copy.Parts = nil
		if err := c.readParts(ctx, &copy); err != nil {
			return nil, false, err
		}
	}
	out := make([]contractTerm, 0, min(len(rows), contractPage))
	for _, row := range rows[:min(len(rows), contractPage)] {
		term := contractTerm{IRI: bare(row["s"]), SourceIRI: contractText(row, "source"), Contract: contractText(row, "id"),
			Edition: contractText(row, "edition"), Status: contractText(row, "status"), Revision: contractText(row, "revision"),
			ContractURL: bare(row["entry"])}
		if label := contractText(row, "label"); label != "" {
			term.Label = label[1:]
		}
		if definition := contractText(row, "definition"); definition != "" {
			term.Definition = definition[1:]
		}
		out = append(out, term)
	}
	return out, len(rows) > contractPage, nil
}
