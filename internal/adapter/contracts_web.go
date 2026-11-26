// Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
package adapter

import (
	"context"
	"errors"
	"net/http"
	"net/url"
	"strconv"
	"strings"
)

type contractRDF string

func contractQueryParams(r *http.Request, names ...string) (url.Values, error) {
	values, err := url.ParseQuery(r.URL.RawQuery)
	if err != nil || len(r.URL.RawQuery) > 4096 {
		return nil, bad("検索条件が不正です。")
	}
	for k, v := range values {
		allowed := false
		for _, name := range names {
			allowed = allowed || k == name
		}
		if !allowed || len(v) != 1 {
			return nil, bad("検索条件が不正です。")
		}
	}
	return values, nil
}

func contractOffset(q url.Values) (int, error) {
	if q.Get("offset") == "" {
		return 0, nil
	}
	offset, err := strconv.Atoi(q.Get("offset"))
	if err != nil || offset < 0 || offset > 10000 {
		return 0, bad("検索位置が不正です。")
	}
	return offset, nil
}

func contractWebError(err error) error {
	var fault *contractFault
	if !errors.As(err, &fault) {
		return err
	}
	switch fault.Code {
	case "not_found":
		return &webFault{404, fault.Code, "指定された契約、版、または文書が見つかりません。"}
	case "revision_conflict":
		return &webFault{409, fault.Code, "下書きが更新されました。契約を開き直してください。"}
	case "output_limit":
		return &webFault{413, fault.Code, "取得できるデータ量の上限を超えています。"}
	default:
		return bad("契約の指定または検索条件が不正です。")
	}
}

func (p *PublicWeb) contracts(ctx context.Context, r *http.Request, route string) (any, error) {
	c := contractCatalog{origin: p.adapter.cfg.ContractsOrigin, selectRows: p.query}
	if c.origin == "" {
		return nil, &webFault{404, "not_found", "契約カタログは公開されていません。"}
	}
	if route == "contracts" {
		q, err := contractQueryParams(r, "q", "status", "offset")
		if err != nil {
			return nil, err
		}
		offset, err := contractOffset(q)
		if err != nil {
			return nil, err
		}
		items, more, err := c.list(ctx, strings.TrimSpace(q.Get("q")), q.Get("status"), offset)
		return map[string]any{"items": items, "has_more": more, "offset": offset, "page_size": contractPage}, contractWebError(err)
	}
	names := []string{"contract", "edition", "revision", "offset", "term"}
	if route == "contract-rdf" {
		names = []string{"contract", "edition", "revision", "part"}
	}
	q, err := contractQueryParams(r, names...)
	if err != nil {
		return nil, err
	}
	ref := contractRef{Contract: q.Get("contract"), Edition: q.Get("edition"), Revision: q.Get("revision")}
	entry, err := c.entry(ctx, ref)
	if err != nil {
		return nil, contractWebError(err)
	}
	if route == "contract-rdf" {
		document, err := c.document(ctx, entry, q.Get("part"))
		return contractRDF(document), contractWebError(err)
	}
	offset, err := contractOffset(q)
	if err != nil {
		return nil, err
	}
	terms, more, err := c.terms(ctx, "", "", offset, &entry, false)
	if err != nil {
		return nil, contractWebError(err)
	}
	result := map[string]any{"contract": entry, "terms": terms, "terms_has_more": more, "offset": offset, "page_size": contractPage}
	if fragment := q.Get("term"); fragment != "" {
		selected, _, err := c.terms(ctx, entry.VocabularyIRI+fragment, "", 0, &entry, true)
		if err != nil {
			return nil, contractWebError(err)
		}
		if len(selected) > 0 {
			result["selected_term"] = selected[0]
		}
	}
	return result, nil
}
