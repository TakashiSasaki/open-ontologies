// Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
package adapter

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"strings"
)

type contractSearchInput struct {
	Query  string `json:"query"`
	Kind   string `json:"kind"`
	Status string `json:"status"`
	Offset int    `json:"offset"`
}

type contractGetInput struct {
	contractRef
	IRI       string `json:"iri"`
	Part      string `json:"part"`
	RequestID string `json:"request_id"`
}

type contractTool struct {
	description string
	properties  map[string]any
	required    []string
}

func contractString(description string) map[string]any {
	return map[string]any{"type": "string", "description": description}
}

func contractExamples() map[string]any {
	return map[string]any{"type": "object", "maxProperties": 8, "additionalProperties": map[string]any{"type": "string"},
		"description": "Named synthetic examples as inline Turtle. Keys are lowercase slugs."}
}

func contractRefSchema() map[string]any {
	return map[string]any{"type": "object", "additionalProperties": false, "required": []string{"contract", "edition"},
		"properties": map[string]any{"contract": contractString("Contract slug."), "edition": contractString("draft or a specific release version."),
			"revision": contractString("Optional expected revision.")}}
}

var contractTools = map[string]contractTool{
	"onto_contract_save_draft": {"Create or replace one public draft. Creation requires an absent draft. Supply expected_revision when editing. A caller-chosen request_id identifies the transaction, including when the reply is lost.",
		map[string]any{"contract": contractString("Lowercase contract slug."), "request_id": contractString("Unique request ID for this edition."),
			"expected_revision": contractString("Current draft revision for replacement."), "title": contractString("Display title."),
			"description": contractString("Purpose and definitions."), "source_iri": contractString("Optional source IRI."),
			"ontology_turtle": contractString("Inline Turtle vocabulary."), "shapes_turtle": contractString("Optional inline SHACL Turtle."),
			"examples": contractExamples()}, []string{"contract", "request_id", "title", "ontology_turtle"}},
	"onto_contract_publish": {"Freeze the specified draft revision under a new public release version. An existing version is immutable through these tools.",
		map[string]any{"contract": contractString("Contract slug."), "version": contractString("Version starting with a digit, e.g. 1.0."),
			"expected_revision": contractString("Exact draft revision to release."), "request_id": contractString("Unique request ID for this edition.")},
		[]string{"contract", "version", "expected_revision", "request_id"}},
	"onto_contract_search": {"Search contract editions and vocabulary terms in the public default graph and registered contract graphs. Results identify the edition and status where recorded.",
		map[string]any{"query": contractString("Name, definition or IRI. Required when kind is term."),
			"kind":   map[string]any{"type": "string", "enum": []string{"all", "contract", "term"}},
			"status": map[string]any{"type": "string", "enum": []string{"draft", "released"}},
			"offset": map[string]any{"type": "integer", "minimum": 0, "maximum": 10000}}, nil},
	"onto_contract_get": {"Read a contract edition or look up a vocabulary term by exact IRI. Optionally return one Turtle document or look up a previous mutation by request_id.",
		map[string]any{"contract": contractString("Contract slug. Supply contract OR iri."), "iri": contractString("Exact contract or term IRI."),
			"edition":  contractString("draft or a version, or omit to select the latest release and fall back to the draft."),
			"revision": contractString("Optional expected revision."), "part": contractString("ontology, shapes or example-<name> to retrieve Turtle."),
			"request_id": contractString("Look up a draft or release operation. Requires contract and edition.")}, nil},
	"onto_contract_compare": {"Compare two exact contract editions. Compare RDF and SHACL, then run the same named examples against both editions in isolation. Reports compatibility for those examples.",
		map[string]any{"old": contractRefSchema(), "new": contractRefSchema(), "examples": contractExamples()}, []string{"old", "new"}},
}

func appendContractTools(raw json.RawMessage) (json.RawMessage, error) {
	var result object
	var tools []object
	if err := json.Unmarshal(raw, &result); err != nil {
		return nil, err
	}
	if err := json.Unmarshal(result["tools"], &tools); err != nil {
		return nil, err
	}
	for _, tool := range tools {
		if _, exists := contractTools[str(tool, "name")]; exists {
			return nil, errors.New("native tool conflicts with a contract tool")
		}
	}
	for _, name := range []string{"onto_contract_save_draft", "onto_contract_publish", "onto_contract_search", "onto_contract_get", "onto_contract_compare"} {
		def := contractTools[name]
		schema := map[string]any{"type": "object", "properties": def.properties, "additionalProperties": false}
		if len(def.required) > 0 {
			schema["required"] = def.required
		}
		tools = append(tools, object{"name": marshal(name), "description": marshal(def.description), "inputSchema": marshal(schema)})
	}
	result["tools"] = marshal(tools)
	return marshal(result), nil
}

func decodeContractArgs(args object, input any) error {
	decoder := json.NewDecoder(bytes.NewReader(marshal(args)))
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(input); err != nil {
		return contractError("invalid_arguments", err.Error())
	}
	return nil
}

func (a *Adapter) contractTool(ctx context.Context, name string, args object) (json.RawMessage, error) {
	if a.cfg.ContractsOrigin == "" {
		return jsonTool(object{"error": marshal("The contract registry is disabled."), "error_code": marshal("feature_unavailable")}), nil
	}
	out, err := a.runContractTool(ctx, name, args)
	if err != nil {
		var fault *contractFault
		if !errors.As(err, &fault) {
			return nil, err
		}
		out = object{"error": marshal(fault.Message), "error_code": marshal(fault.Code)}
		if fault.CurrentRevision != "" {
			out["current_revision"] = marshal(fault.CurrentRevision)
		}
		if fault.RequestID != "" {
			out["request_id"] = marshal(fault.RequestID)
		}
		return jsonTool(out), nil
	}
	return jsonTool(out), nil
}

func (a *Adapter) runContractTool(ctx context.Context, name string, args object) (object, error) {
	switch name {
	case "onto_contract_save_draft":
		var input draftInput
		if err := decodeContractArgs(args, &input); err != nil {
			return nil, err
		}
		receipt, err := a.saveContractDraft(ctx, input)
		return contractWriteResult(receipt), err
	case "onto_contract_publish":
		var input publishInput
		if err := decodeContractArgs(args, &input); err != nil {
			return nil, err
		}
		receipt, err := a.publishContract(ctx, input)
		return contractWriteResult(receipt), err
	case "onto_contract_search":
		var input contractSearchInput
		if err := decodeContractArgs(args, &input); err != nil {
			return nil, err
		}
		return a.contractCatalog().search(ctx, input)
	case "onto_contract_get":
		var input contractGetInput
		if err := decodeContractArgs(args, &input); err != nil {
			return nil, err
		}
		return a.contractCatalog().get(ctx, input)
	case "onto_contract_compare":
		var input contractCompareInput
		if err := decodeContractArgs(args, &input); err != nil {
			return nil, err
		}
		return a.compareContracts(ctx, input)
	}
	return nil, errors.New("unknown contract tool")
}

func contractWriteResult(r *contractReceipt) object {
	if r == nil {
		return nil
	}
	return object{"ok": marshal(true), "receipt": marshal(r), "replayed": marshal(r.replay), "persistent_store_modified": marshal(!r.replay)}
}

func (c contractCatalog) search(ctx context.Context, input contractSearchInput) (object, error) {
	if input.Kind != "all" && input.Kind != "" && input.Kind != "contract" && input.Kind != "term" {
		return nil, contractError("invalid_arguments", "kind must be all, contract or term")
	}
	input.Query = strings.TrimSpace(input.Query)
	out := object{"page_size": marshal(contractPage), "offset": marshal(input.Offset)}
	if input.Kind != "term" {
		found, more, err := c.list(ctx, input.Query, input.Status, input.Offset)
		if err != nil {
			return nil, err
		}
		out["contracts"], out["contracts_has_more"] = marshal(found), marshal(more)
	}
	if input.Kind == "term" || (input.Kind != "contract" && input.Query != "") {
		found, more, err := c.terms(ctx, input.Query, input.Status, input.Offset, nil, false)
		if err != nil {
			return nil, err
		}
		out["terms"], out["terms_has_more"] = marshal(found), marshal(more)
	}
	return out, nil
}

func (c contractCatalog) get(ctx context.Context, input contractGetInput) (object, error) {
	if (input.Contract == "") == (input.IRI == "") {
		return nil, contractError("invalid_arguments", "provide exactly one of contract or iri")
	}
	if input.IRI != "" {
		if input.Part != "" || input.RequestID != "" {
			return nil, contractError("invalid_arguments", "part and request_id require a contract slug")
		}
		if path, own := strings.CutPrefix(input.IRI, c.origin+"/contracts/"); own {
			id, edition, hasEdition := strings.Cut(path, "/")
			if input.Edition != "" && hasEdition && input.Edition != edition {
				return nil, contractError("invalid_arguments", "IRI and edition disagree")
			}
			input.Contract = id
			if hasEdition {
				input.Edition = edition
			}
		} else {
			var scope *contractEntry
			if input.Edition != "" || input.Revision != "" {
				path, own := strings.CutPrefix(input.IRI, c.origin+"/vocab/")
				id, _, hasTerm := strings.Cut(path, "#")
				if !own || !hasTerm {
					return nil, contractError("invalid_arguments", "edition filtering requires a managed vocabulary IRI")
				}
				entry, err := c.entry(ctx, contractRef{Contract: id, Edition: input.Edition, Revision: input.Revision})
				if err != nil {
					return nil, err
				}
				scope = &entry
			}
			terms, more, err := c.terms(ctx, input.IRI, "", 0, scope, true)
			if err != nil {
				return nil, err
			}
			return object{"terms": marshal(terms), "terms_has_more": marshal(more)}, nil
		}
	}
	if input.RequestID != "" {
		if err := input.contractRef.validate(); err != nil {
			return nil, err
		}
		if input.Edition == "" || input.Part != "" || input.Revision != "" || !contractRequestID.MatchString(input.RequestID) {
			return nil, contractError("invalid_arguments", "receipt lookup requires contract, edition and valid request_id")
		}
		rev, _, err := c.operationRecord(ctx, c.entryURL(input.Contract, input.Edition), input.RequestID)
		if err != nil {
			return nil, err
		}
		if rev == "" {
			return nil, contractError("not_found", "request_id was not found")
		}
		return object{"contract": marshal(input.Contract), "edition": marshal(input.Edition),
			"request_id": marshal(input.RequestID), "revision": marshal(rev), "url": marshal(c.entryURL(input.Contract, input.Edition))}, nil
	}
	entry, err := c.entry(ctx, input.contractRef)
	if err != nil {
		return nil, err
	}
	out := object{"contract": marshal(entry)}
	if input.Part != "" {
		doc, err := c.document(ctx, entry, input.Part)
		if err != nil {
			return nil, err
		}
		out["turtle"], out["part"] = marshal(doc), marshal(input.Part)
		return out, nil
	}
	terms, more, err := c.terms(ctx, "", "", 0, &entry, false)
	if err != nil {
		return nil, err
	}
	out["terms"], out["terms_has_more"] = marshal(terms), marshal(more)
	return out, nil
}
