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

const publicNamespaceLimit = 4096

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
	Label      string `json:"label,omitempty"`
}

type publicOntology struct {
	ID          string   `json:"id"`
	Label       string   `json:"label"`
	VersionIRIs []string `json:"version_iris"`
}

// Read names of the requested namespaces or explicitly associated definitions
// from the selected graph. A label on a member term is not a vocabulary label.
func (p *PublicWeb) vocabularyLabels(ctx context.Context, graph string, namespaces []string) (map[string]string, error) {
	labels := make(map[string]string)
	nodes := make([]string, 0, len(namespaces))
	values := make([]string, 0, len(namespaces))
	for _, ns := range namespaces {
		if len(ns) > publicNamespaceLimit {
			continue
		}
		iri, err := normalizeIRI(ns)
		if err != nil || iri != "<"+ns+">" {
			continue
		}
		nodes = append(nodes, iri)
		values = append(values, rdfString(ns))
	}
	if len(nodes) == 0 {
		return labels, nil
	}
	iriValues := strings.Join(nodes, " ")
	declaredNamespace := scoped(graph, `?definition <http://purl.org/vocab/vann/preferredNamespaceUri> ?declared .`)
	definingOntology := scoped(graph, `?node <http://www.w3.org/2000/01/rdf-schema#isDefinedBy> ?definition .
  ?definition a ?definitionType . VALUES ?definitionType { <http://www.w3.org/2002/07/owl#Ontology> <http://purl.org/vocommons/voaf#Vocabulary> }`)
	labelPattern := scoped(graph, `?definition ?predicate ?value . VALUES (?predicate ?predicateRank) {
  (<http://purl.org/dc/terms/title> "0")
  (<http://purl.org/dc/elements/1.1/title> "1")
  (<http://www.w3.org/2000/01/rdf-schema#label> "2")
  (<http://www.w3.org/2004/02/skos/core#prefLabel> "3")
}`)
	// Fixed-width ranks let MIN choose the source, language and predicate in
	// order, then use the text itself to break ties deterministically. Resolve
	// the requested definition nodes before joining the graph's label triples.
	query := `SELECT ?namespace (MIN(CONCAT(?sourceRank, ?languageRank, ?predicateRank, ?text)) AS ?ranked) WHERE {
  { SELECT ?namespace ?definition ?sourceRank WHERE {
    { VALUES ?definition { ` + iriValues + ` } BIND(STR(?definition) AS ?namespace) BIND("0" AS ?sourceRank) }
    UNION { ` + declaredNamespace + ` BIND(STR(?declared) AS ?namespace) BIND("1" AS ?sourceRank) }
    UNION { VALUES ?node { ` + iriValues + ` } ` + definingOntology + ` BIND(STR(?node) AS ?namespace) BIND("2" AS ?sourceRank) }
    VALUES ?namespace { ` + strings.Join(values, " ") + ` }
  } }
  ` + labelPattern + `
  FILTER(isLiteral(?value) && REGEX(STR(?value), "\\S"))
  BIND(LANG(?value) AS ?language)
  BIND(IF(LANGMATCHES(?language,"ja"),"0",IF(LANGMATCHES(?language,"en"),"1",IF(?language="","2","3"))) AS ?languageRank)
  BIND(SUBSTR(REPLACE(STR(?value),"^\\s+|\\s+$",""),1,160) AS ?text)
} GROUP BY ?namespace`
	rows, err := p.query(ctx, query)
	if err != nil {
		return nil, err
	}
	const rankLength = 3
	for _, row := range rows {
		if ranked := rdfText(row["ranked"]); len(ranked) > rankLength {
			labels[rdfText(row["namespace"])] = strings.TrimSpace(ranked[rankLength:])
		}
	}
	return labels, nil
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
	namespaces := make([]string, 0, cap(groups))
	var classes, properties uint64
	for _, row := range rows[:min(len(rows), 100)] {
		classCount, classErr := strconv.ParseUint(rdfText(row["classes"]), 10, 64)
		propertyCount, propertyErr := strconv.ParseUint(rdfText(row["properties"]), 10, 64)
		namespace := rdfText(row["namespace"])
		if classErr != nil || propertyErr != nil || namespace == "" {
			return nil, failed("query_failed", "語彙の集計を読み取れませんでした。")
		}
		groups = append(groups, publicVocabulary{Namespace: namespace, Classes: classCount, Properties: propertyCount})
		namespaces = append(namespaces, namespace)
		classes += classCount
		properties += propertyCount
	}
	labels, e := p.vocabularyLabels(ctx, g, namespaces)
	if e != nil {
		return nil, e
	}
	for i := range groups {
		groups[i].Label = labels[groups[i].Namespace]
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
