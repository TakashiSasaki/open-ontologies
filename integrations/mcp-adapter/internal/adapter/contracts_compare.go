// Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
package adapter

import (
	"context"
	"encoding/json"
	"sort"
	"strings"
)

type contractCompareInput struct {
	Old      contractRef       `json:"old"`
	New      contractRef       `json:"new"`
	Examples map[string]string `json:"examples"`
}

type comparedSample struct {
	Name   string             `json:"name"`
	Origin string             `json:"origin"`
	Old    contractValidation `json:"old"`
	New    contractValidation `json:"new"`
	Change string             `json:"change"`
}

type contractValidation struct {
	Conforms *bool  `json:"conforms"`
	Complete bool   `json:"complete"`
	Reason   string `json:"reason,omitempty"`
	Report   object `json:"report,omitempty"`
}

type comparisonSample struct{ name, origin, turtle string }

func (a *Adapter) compareContracts(ctx context.Context, input contractCompareInput) (object, error) {
	if input.Old.Edition == "" || input.New.Edition == "" || len(input.Examples) > 8 {
		return nil, contractError("invalid_arguments", "select both editions explicitly and provide at most eight inline examples")
	}
	c := a.contractCatalog()
	var entries [2]contractEntry
	var ontology, shapes [2]string
	var samples []comparisonSample
	for i, ref := range []contractRef{input.Old, input.New} {
		entry, err := c.entry(ctx, ref)
		if err != nil {
			return nil, err
		}
		entries[i] = entry
		origin := []string{"old", "new"}[i]
		for _, part := range entry.Parts {
			text, err := c.document(ctx, entry, part.Name)
			if err != nil {
				return nil, err
			}
			switch part.Name {
			case "ontology":
				ontology[i] = text
			case "shapes":
				shapes[i] = text
			default:
				samples = append(samples, comparisonSample{strings.TrimPrefix(part.Name, "example-"), origin, text})
			}
		}
	}
	exampleBytes := 0
	for name, doc := range input.Examples {
		if !contractSlug.MatchString(name) || strings.TrimSpace(doc) == "" {
			return nil, contractError("invalid_arguments", "inline example names must be lowercase slugs and content must be Turtle")
		}
		exampleBytes += len(doc)
		samples = append(samples, comparisonSample{name, "inline", doc})
	}
	if exampleBytes > contractLimit {
		return nil, contractError("input_too_large", "inline Turtle examples exceed the 384 KiB combined limit")
	}
	sort.Slice(samples, func(i, j int) bool {
		if samples[i].name != samples[j].name {
			return samples[i].name < samples[j].name
		}
		return samples[i].origin < samples[j].origin
	})
	diffs := object{}
	diffsExact := true
	for _, pair := range []struct {
		name string
		docs [2]string
	}{{"ontology", ontology}, {"shapes", shapes}} {
		if pair.docs[0] == "" && pair.docs[1] == "" {
			continue
		}
		raw, err := a.diff(ctx, nil, object{"old_content": marshal(pair.docs[0]), "new_content": marshal(pair.docs[1])})
		if err != nil {
			return nil, err
		}
		report, err := payload(raw)
		if err != nil {
			return nil, err
		}
		diffs[pair.name] = marshal(report)
		diffsExact = diffsExact && boolean(report, "exact")
	}

	results := make([]comparedSample, 0, len(samples))
	complete := len(samples) > 0
	oldToNew, newToOld := []string{}, []string{}
	_, err := a.withWorker(ctx, func(w *worker) (json.RawMessage, error) {
		for _, sample := range samples {
			old, err := validateContractSample(w, ontology[0], shapes[0], sample.turtle)
			if err != nil {
				return nil, err
			}
			next, err := validateContractSample(w, ontology[1], shapes[1], sample.turtle)
			if err != nil {
				return nil, err
			}
			result := comparedSample{Name: sample.name, Origin: sample.origin, Old: old, New: next, Change: "undetermined"}
			if old.Complete && next.Complete {
				result.Change = "same_verdict"
				if *old.Conforms && !*next.Conforms {
					result.Change = "old_accepts_new_rejects"
					oldToNew = append(oldToNew, sample.origin+"/"+sample.name)
				}
				if !*old.Conforms && *next.Conforms {
					result.Change = "new_accepts_old_rejects"
					newToOld = append(newToOld, sample.origin+"/"+sample.name)
				}
			} else {
				complete = false
			}
			results = append(results, result)
		}
		return nil, nil
	})
	if err != nil {
		return nil, err
	}
	return object{"old": marshal(entries[0]), "new": marshal(entries[1]), "diff": marshal(diffs), "diff_exact": marshal(diffsExact),
		"samples": marshal(results), "validation_complete": marshal(complete), "complete": marshal(complete && diffsExact),
		"old_accepts_new_rejects": marshal(oldToNew), "new_accepts_old_rejects": marshal(newToOld),
		"scope": marshal("these examples, selected editions and supplied declarations"), "persistent_store_modified": marshal(false)}, nil
}

func validateContractSample(w *worker, ontology, shapes, sample string) (contractValidation, error) {
	if strings.TrimSpace(shapes) == "" {
		return contractValidation{Reason: "no_shapes"}, nil
	}
	if _, err := w.checked("onto_clear", object{}); err != nil {
		return contractValidation{}, err
	}
	if _, err := w.checked("onto_load", object{"turtle": marshal(ontology)}); err != nil {
		return contractValidation{}, err
	}
	raw, err := w.call("onto_load", object{"turtle": marshal(sample)})
	if err != nil {
		return contractValidation{}, err
	}
	if _, err := payload(raw); err != nil {
		return contractValidation{Reason: "invalid_sample_turtle"}, nil
	}
	raw, err = w.call("onto_shacl", object{"shapes": marshal(shapes), "inline": marshal(true)})
	if err != nil {
		return contractValidation{}, err
	}
	report, err := payload(raw)
	if err != nil {
		return contractValidation{Reason: "shacl_error"}, nil
	}
	var info struct {
		Conforms   *bool             `json:"conforms"`
		FocusNodes int               `json:"focus_nodes"`
		Skipped    []json.RawMessage `json:"skipped_constraints"`
		Scope      struct {
			Complete *bool `json:"complete"`
		} `json:"scope"`
	}
	if err := json.Unmarshal(marshal(report), &info); err != nil {
		return contractValidation{Reason: "invalid_shacl_report"}, nil
	}
	if len(marshal(report)) > 64<<10 {
		// Keep the verdict and counts when a large report would overwhelm
		// the combined comparison response.
		report = object{"conforms": marshal(info.Conforms), "focus_nodes": marshal(info.FocusNodes),
			"violation_count": report["violation_count"], "details_omitted": marshal(true)}
		if len(report["violation_count"]) == 0 {
			delete(report, "violation_count")
		}
	}
	out := contractValidation{Conforms: info.Conforms, Report: report}
	switch {
	case len(info.Skipped) > 0:
		out.Reason = "skipped_constraints"
	case info.Scope.Complete != nil && !*info.Scope.Complete:
		out.Reason = "incomplete_scope"
	case info.FocusNodes == 0:
		out.Reason = "no_focus_nodes"
	case info.Conforms == nil:
		out.Reason = "undetermined"
	default:
		out.Complete = true
	}
	return out, nil
}
