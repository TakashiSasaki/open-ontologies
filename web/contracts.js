// Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
"use strict";

const at = (id) => document.getElementById(id);
const api = "/web-api/v1/";
const path = location.pathname.split("/").filter(Boolean);
const isList = path[0] === "contracts" && (path.length === 1 || path[1] === "index.html");
const isVocabulary = path[0] === "vocab";
const form = at("contract-search");
const status = at("contract-status");
const pager = at("contract-pager");
let pending;
let offset = 0;
let pageSize = 25;

function element(tag, label, className) {
  const node = document.createElement(tag);
  node.textContent = label;
  if (className) node.className = className;
  return node;
}

function localPath(url) {
  const parsed = new URL(url);
  return parsed.pathname + parsed.search + parsed.hash;
}

function editionLabel(record) {
  return record.status === "draft" ? "下書き" : "確定版 " + record.edition;
}

function setPager(more, size) {
  pageSize = size;
  pager.hidden = offset === 0 && !more;
  at("contract-prev").disabled = offset === 0;
  at("contract-next").disabled = !more;
  at("contract-page-number").textContent = (Math.floor(offset / size) + 1) + " ページ";
}

function renderList(data) {
  const rows = data.items.map((record) => {
    const row = element("li", "");
    const line = element("div", "", "contract-meta");
    const link = element("a", record.title, "contract-name");
    link.href = localPath(record.url);
    line.append(link, element("span", editionLabel(record), "contract-badge"));
    row.append(line, element("code", record.url));
    if (record.description) row.append(element("p", record.description));
    return row;
  });
  at("contract-list").replaceChildren(...rows);
  at("contract-list").hidden = !rows.length;
  status.textContent = rows.length ? "" : (at("contract-query").value || at("contract-state").value
    ? "条件に該当する契約はありません。" : "公開データ契約はまだ登録されていません。");
  setPager(data.has_more, data.page_size);
}

function renderDetail(data, focusTerm) {
  const record = data.contract;
  at("contract-title").textContent = record.title;
  document.title = record.title + " — Open Ontologies";
  at("contract-edition").textContent = editionLabel(record);
  at("contract-updated").textContent = new Date(record.updated_at).toLocaleString("ja-JP", {timeZone: "Asia/Tokyo"}) + " JST";
  at("contract-description").textContent = record.description || "";
  at("contract-description").hidden = !record.description;
  at("contract-iri").textContent = record.url;
  at("contract-revision").textContent = record.revision;
  const namespace = at("contract-namespace");
  namespace.href = localPath(record.vocabulary_url);
  namespace.textContent = record.vocabulary_iri;
  const source = at("contract-source");
  source.replaceChildren();
  if (record.source_iri) {
    if (/^https?:\/\//i.test(record.source_iri)) {
      const link = element("a", record.source_iri);
      link.href = record.source_iri;
      source.append(link);
    } else {
      source.append(element("code", record.source_iri));
    }
  }
  source.hidden = at("contract-source-label").hidden = !record.source_iri;

  const docs = record.parts.map((part) => {
    const label = part.name === "ontology" ? "RDF 語彙（Turtle）"
      : part.name === "shapes" ? "SHACL 制約（Turtle）"
      : "サンプル " + part.name.slice("example-".length);
    const link = element("a", label);
    link.href = localPath(part.url);
    const row = element("li", "");
    row.append(link);
    return row;
  });
  at("contract-documents").replaceChildren(...docs);

  const terms = [...data.terms];
  if (data.selected_term && !terms.some((term) => term.iri === data.selected_term.iri)) {
    terms.unshift(data.selected_term);
  }
  const termRows = terms.map((term) => {
    const row = element("li", "");
    const owned = term.iri.startsWith(record.vocabulary_iri);
    const fragment = owned ? term.iri.slice(record.vocabulary_iri.length) : "";
    const termTitle = element("h3", term.label || fragment || term.iri);
    if (owned && fragment) {
      row.id = fragment;
      const link = element("a", termTitle.textContent);
      link.href = localPath(record.vocabulary_url) + "#" + encodeURIComponent(fragment);
      termTitle.replaceChildren(link);
    }
    row.append(termTitle, element("code", term.iri));
    if (term.definition) row.append(element("p", term.definition));
    return row;
  });
  at("contract-term-list").replaceChildren(...termRows);
  at("contract-terms").hidden = !termRows.length;
  at("contract-detail").hidden = false;
  status.textContent = focusTerm && !data.selected_term ? "指定の用語はこの版にありません。" : "";
  setPager(data.terms_has_more, data.page_size);
  if (focusTerm) document.getElementById(focusTerm)?.scrollIntoView();
}

async function load() {
  pending?.abort();
  const request = new AbortController();
  pending = request;
  status.textContent = "公開データを読み込んでいます…";
  pager.hidden = true;
  try {
    const params = new URLSearchParams();
    let focusTerm = "";
    if (isList) {
      const query = at("contract-query").value.trim();
      const state = at("contract-state").value;
      if (query) params.set("q", query);
      if (state) params.set("status", state);
      history.replaceState(null, "", "/contracts/" + (params.size ? "?" + params : ""));
    } else {
      params.set("contract", path[1] || "");
      if (!isVocabulary && path[2]) params.set("edition", path[2]);
      if (isVocabulary && location.hash.length > 1) {
        focusTerm = decodeURIComponent(location.hash.slice(1));
        params.set("term", focusTerm);
      }
    }
    if (offset) params.set("offset", String(offset));
    const response = await fetch(api + (isList ? "contracts?" : "contract?") + params, {
      cache: "no-store", signal: request.signal
    });
    const data = await response.json();
    if (request.signal.aborted) return;
    if (!response.ok) throw new Error(data.error?.message || "取得に失敗しました。");
    if (isList) renderList(data);
    else renderDetail(data, focusTerm);
  } catch (error) {
    if (request.signal.aborted) return;
    status.textContent = error instanceof TypeError ? "公開データに接続できません。再読み込みしてください。" : error.message;
    at("contract-list").hidden = at("contract-detail").hidden = at("contract-terms").hidden = true;
  }
}

if (isList) {
  const params = new URLSearchParams(location.search);
  at("contract-query").value = (params.get("q") || "").slice(0, 128);
  at("contract-state").value = ["draft", "released"].includes(params.get("status")) ? params.get("status") : "";
  form.hidden = false;
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    offset = 0;
    load();
  });
  at("contract-state").addEventListener("change", () => {
    offset = 0;
    load();
  });
} else {
  at("contract-back").hidden = false;
  if (isVocabulary) window.addEventListener("hashchange", () => load());
}
at("contract-prev").addEventListener("click", () => { offset = Math.max(0, offset - pageSize); load(); });
at("contract-next").addEventListener("click", () => { offset += pageSize; load(); });
load();
