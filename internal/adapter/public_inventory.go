// Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
package adapter

import (
	"context"
	"net/http"
	"sort"
	"strconv"
	"strings"
	"time"
)

const publicDeclarations = `?s a ?type . VALUES (?type ?kind) {
  (<http://www.w3.org/2002/07/owl#Class> "class")
  (<http://www.w3.org/2000/01/rdf-schema#Class> "class")
  (<http://www.w3.org/1999/02/22-rdf-syntax-ns#Property> "property")
  (<http://www.w3.org/2002/07/owl#ObjectProperty> "property")
  (<http://www.w3.org/2002/07/owl#DatatypeProperty> "property")
  (<http://www.w3.org/2002/07/owl#AnnotationProperty> "property")
} FILTER(isIRI(?s)) `

// Use one grouping expression for both inventory and drill-down. FIBO's
// module paths share a family, while OBO identifiers share a host and path.
const namespaceBinding = `
BIND(STR(?s) AS ?iri)
BIND(IF(STRSTARTS(?iri,"https://spec.edmcouncil.org/fibo/ontology/"),
  "https://spec.edmcouncil.org/fibo/ontology/",
  IF((STRSTARTS(?iri,"http://purl.obolibrary.org/obo/") || STRSTARTS(?iri,"https://purl.obolibrary.org/obo/")) && REGEX(?iri,"/[A-Za-z0-9]+_[0-9]+$"),
    REPLACE(?iri,"[0-9]+$",""),
    IF(CONTAINS(?iri,"#"),REPLACE(?iri,"[^#]*$",""),REPLACE(?iri,"[^/:]*$",""))
  )) AS ?namespace) `

type publicVocabulary struct {
	Namespace  string `json:"namespace"`
	Classes    uint64 `json:"classes"`
	Properties uint64 `json:"properties"`
}

type publicOntology struct {
	ID          string   `json:"id"`
	Label       string   `json:"label"`
	VersionIRIs []string `json:"version_iris"`
}

func (p *PublicWeb) inventory(ctx context.Context, r *http.Request) (any, error) {
	if e := allowedQuery(r, "graph"); e != nil {
		return nil, e
	}
	g, e := p.graph(r)
	if e != nil {
		return nil, e
	}
	triples, e := p.tripleCount(ctx, g)
	if e != nil {
		return nil, e
	}
	declarations := `{ SELECT DISTINCT ?s ?kind WHERE { ` + scoped(g, publicDeclarations) + ` } } `
	counts := `(SUM(IF(?kind="class",1,0)) AS ?classes) (SUM(IF(?kind="property",1,0)) AS ?properties)`
	rows, e := p.query(ctx, `SELECT ?namespace `+counts+` WHERE { `+declarations+namespaceBinding+` } GROUP BY ?namespace ORDER BY DESC(COUNT(*)) ?namespace LIMIT 101`)
	if e != nil {
		return nil, e
	}
	groups := make([]publicVocabulary, 0, min(len(rows), 100))
	var classes, properties uint64
	for _, row := range rows[:min(len(rows), 100)] {
		classCount, classErr := strconv.ParseUint(rdfText(row["classes"]), 10, 64)
		propertyCount, propertyErr := strconv.ParseUint(rdfText(row["properties"]), 10, 64)
		namespace := rdfText(row["namespace"])
		if classErr != nil || propertyErr != nil || namespace == "" {
			return nil, failed("query_failed", "語彙の集計を読み取れませんでした。")
		}
		groups = append(groups, publicVocabulary{namespace, classCount, propertyCount})
		classes += classCount
		properties += propertyCount
	}
	ontologyPattern := `?s a <http://www.w3.org/2002/07/owl#Ontology> . FILTER(isIRI(?s))
OPTIONAL { ?s ?titlePredicate ?title . VALUES ?titlePredicate {
  <http://www.w3.org/2000/01/rdf-schema#label> <http://purl.org/dc/elements/1.1/title> <http://purl.org/dc/terms/title>
} FILTER(isLiteral(?title)) }
OPTIONAL { ?s <http://www.w3.org/2002/07/owl#versionIRI> ?version . FILTER(isIRI(?version)) }`
	metadata, e := p.query(ctx, `SELECT ?s (MIN(SUBSTR(STR(?title),1,160)) AS ?label)
(GROUP_CONCAT(DISTINCT STR(?version); SEPARATOR=" ") AS ?versions) WHERE { `+scoped(g, ontologyPattern)+` } GROUP BY ?s ORDER BY ?s LIMIT 51`)
	if e != nil {
		return nil, e
	}
	ontologies := make([]publicOntology, 0, min(len(metadata), 50))
	for _, row := range metadata[:min(len(metadata), 50)] {
		versions := strings.Fields(rdfText(row["versions"]))
		sort.Strings(versions)
		ontologies = append(ontologies, publicOntology{rdfText(row["s"]), rdfText(row["label"]), versions})
	}
	return map[string]any{
		"graph": g, "graphs": p.graphs, "triples": triples, "classes": classes, "properties": properties,
		"vocabularies": groups, "vocabularies_truncated": len(rows) > 100,
		"ontologies": ontologies, "ontologies_truncated": len(metadata) > 50,
		"observed_at": time.Now().UTC().Format(time.RFC3339), "read_only": true,
	}, nil
}
