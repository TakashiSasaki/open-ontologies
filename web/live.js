/* Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki) */
"use strict";
(() => {
  const $ = (id) => document.getElementById(id);
  const api = "/web-api/v1/";
  const timestamp = (value) => new Date(value).toLocaleString("ja-JP", { timeZone: "Asia/Tokyo", hour12: false }) + " JST";
  const setMessage = (node, text, error = false) => {
    node.textContent = text;
    node.classList.toggle("status-error", error);
  };
  async function request(path, options = {}) {
    const response = await fetch(api + path, { cache: "no-store", credentials: "omit", ...options });
    let data;
    try { data = await response.json(); } catch { throw new Error("応答を読み取れませんでした。少し待って再実行してください。"); }
    if (!response.ok) throw new Error(data.error?.message || "読み取りサービスに接続できませんでした。");
    return data;
  }
  const fallbackError = (error) => error instanceof TypeError ? "ネットワークに接続できません。接続後に再実行してください。" : error.message;
  function element(tag, text) { const node = document.createElement(tag); node.textContent = text; return node; }
  const exploreURL = (params) => "/explore/?" + new URLSearchParams(params);
  // Separate namespaces in the DCMI namespace policy.
  const dcElements = "http://purl.org/dc/elements/1.1/";
  const dcTerms = "http://purl.org/dc/terms/";
  const names = new Map([
    ["https://spec.edmcouncil.org/fibo/ontology/", "FIBO"],
    ["http://purl.obolibrary.org/obo/BFO_", "BFO"],
    ["http://purl.obolibrary.org/obo/bfo.owl", "BFO"],
    ["http://www.w3.org/ns/prov#", "PROV"],
    ["http://www.w3.org/ns/prov-o#", "PROV-O"],
    ["http://xmlns.com/foaf/0.1/", "FOAF"],
    ["http://www.w3.org/2000/01/rdf-schema#", "RDF Schema"],
    ["http://www.w3.org/ns/sosa/", "SOSA"],
    ["https://saref.etsi.org/core/", "SAREF"],
    [dcElements, "Dublin Core Elements 1.1"],
    [dcTerms, "DCMI Metadata Terms"],
    ["http://www.co-ode.org/ontologies/pizza/pizza.owl#", "Pizza Ontology"],
    ["http://www.co-ode.org/ontologies/pizza", "Pizza Ontology"],
  ]);
  const vocabularyAliases = new Map([
    [dcElements, "ダブリンコア dc:"],
    [dcTerms, "ダブリンコア Dublin Core dcterms:"],
  ]);
  function shortName(iri) {
    const known = names.get(iri);
    if (known) return known;
    const parts = iri.replace(/[#/:]+$/, "").split(/[#/:]/);
    const tail = parts.at(-1);
    const parent = parts.at(-2);
    if (parent && /^v?\d+(?:\.\d+)*(?:[-+][a-z0-9.-]+)?$/i.test(tail)) return `${parent} ${tail}`;
    return tail || iri;
  }

  if ($("catalog-search")) {
    const pageSize = 10;
    const selector = $("catalog-graph");
    const filter = $("vocabulary-filter");
    const refreshButton = $("catalog-refresh");
    const table = $("vocabulary-rows");
    const ontologyList = $("ontology-list");
    let graph = new URLSearchParams(location.search).get("graph") || "";
    let snapshot;
    let controller;
    let expanded = false;
    let lastChecked = 0;

    function link(text, params) {
      const a = element("a", text);
      a.href = exploreURL({ graph, ...params });
      return a;
    }
    function renderVocabulary() {
      const query = filter.value.trim().toLowerCase();
      const matching = snapshot.vocabularies.filter(({ namespace, label }) =>
        `${label || ""} ${shortName(namespace)} ${namespace} ${vocabularyAliases.get(namespace) || ""}`.toLowerCase().includes(query));
      const visible = expanded || query ? matching : matching.slice(0, pageSize);
      const focus = table.contains(document.activeElement) ? document.activeElement.href : null;
      table.replaceChildren(...visible.map((group) => {
        const title = group.label || shortName(group.namespace);
        const row = document.createElement("tr");
        const heading = document.createElement("th");
        heading.scope = "row";
        heading.append(link(title, { namespace: group.namespace }), element("code", group.namespace));
        row.append(heading);
        for (const [key, kind, label] of [["classes", "class", "クラス"], ["properties", "property", "プロパティ"]]) {
          const cell = document.createElement("td");
          const text = group[key].toLocaleString("ja-JP");
          if (group[key]) {
            const a = link(text, { namespace: group.namespace, kind });
            a.setAttribute("aria-label", `${title} の${label} ${text}件`);
            cell.append(a);
          } else cell.textContent = text;
          row.append(cell);
        }
        return row;
      }));
      if (focus) [...table.querySelectorAll("a")].find((a) => a.href === focus)?.focus({ preventScroll: true });
      $("vocabulary-count").textContent = matching.length
        ? `${matching.length.toLocaleString()}グループ中 ${visible.length.toLocaleString()}件を表示` + (snapshot.vocabularies_truncated ? "（上位100グループが対象）" : "")
        : query ? "一致するグループはありません。" : "クラス・プロパティの宣言がありません。";
      const more = $("vocabulary-more");
      more.hidden = Boolean(query) || matching.length <= pageSize;
      more.textContent = expanded ? "先頭10グループに戻す" : `すべて表示（${matching.length.toLocaleString()}グループ）`;
      more.setAttribute("aria-expanded", String(expanded));
    }
    function renderOntologies() {
      $("ontology-count").textContent = snapshot.ontologies.length
        ? `${snapshot.ontologies.length.toLocaleString()}件` + (snapshot.ontologies_truncated ? "（先頭50件）" : "")
        : "オントロジー宣言はありません。";
      ontologyList.replaceChildren(...snapshot.ontologies.map((ontology) => {
        const row = document.createElement("li");
        row.append(link(ontology.label || shortName(ontology.id), { id: ontology.id }), element("code", ontology.id));
        if (ontology.version_iris?.length) {
          const versions = document.createElement("details");
          versions.append(element("summary", `版 IRI ${ontology.version_iris.length}件`), ...ontology.version_iris.map((iri) => element("code", iri)));
          row.append(versions);
        }
        return row;
      }));
    }
    async function refreshCatalog() {
      controller?.abort();
      const current = controller = new AbortController();
      refreshButton.setAttribute("aria-disabled", "true");
      lastChecked = Date.now();
      try {
        const data = await request("inventory" + (graph ? "?" + new URLSearchParams({ graph }) : ""), { signal: current.signal });
        if (current.signal.aborted) return;
        const changedGraph = graph !== data.graph;
        graph = data.graph;
        const old = snapshot;
        snapshot = data;
        if (!old || JSON.stringify(old.graphs) !== JSON.stringify(data.graphs)) {
          selector.replaceChildren(...data.graphs.map((id) => {
            const option = element("option", id === "default" ? "既定のグラフ" : id);
            option.value = id;
            return option;
          }));
          $("catalog-graph-label").hidden = data.graphs.length < 2;
        }
        selector.value = graph;
        for (const key of ["triples", "classes", "properties"]) {
          $("catalog-" + key).textContent = data[key].toLocaleString("ja-JP") + (key !== "triples" && data.vocabularies_truncated ? "+" : "");
        }
        filter.disabled = false;
        if (!old || changedGraph || JSON.stringify(old.vocabularies) !== JSON.stringify(data.vocabularies) || old.vocabularies_truncated !== data.vocabularies_truncated) renderVocabulary();
        if (!old || changedGraph || JSON.stringify(old.ontologies) !== JSON.stringify(data.ontologies) || old.ontologies_truncated !== data.ontologies_truncated) renderOntologies();
        setMessage($("catalog-status"), graph === "default" ? "ライブ · 既定の公開グラフ" : "ライブ · " + graph);
        $("catalog-data").dataset.state = "live";
        $("catalog-time").dateTime = data.observed_at;
        $("catalog-time").textContent = "取得 " + timestamp(data.observed_at);
      } catch (error) {
        if (current.signal.aborted) return;
        setMessage($("catalog-status"), snapshot ? "最新の取得に失敗しました。前回の取得結果を表示しています。" : "公開グラフを取得できませんでした。", true);
        $("catalog-data").dataset.state = "error";
      } finally {
        if (controller === current) {
          controller = undefined;
          refreshButton.removeAttribute("aria-disabled");
        }
      }
    }
    $("catalog-search").addEventListener("submit", (event) => {
      event.preventDefault();
      const q = $("catalog-query").value.trim();
      if (q) location.assign(exploreURL(graph ? { graph, q } : { q }));
    });
    filter.addEventListener("input", renderVocabulary);
    $("vocabulary-more").addEventListener("click", () => { expanded = !expanded; renderVocabulary(); });
    refreshButton.addEventListener("click", () => { if (!controller) refreshCatalog(); });
    selector.addEventListener("change", () => {
      graph = selector.value;
      const url = new URL(location.href);
      if (graph === "default") url.searchParams.delete("graph");
      else url.searchParams.set("graph", graph);
      history.replaceState(null, "", url);
      snapshot = undefined;
      table.replaceChildren();
      ontologyList.replaceChildren();
      filter.disabled = true;
      $("vocabulary-more").hidden = true;
      $("vocabulary-count").textContent = "";
      $("ontology-count").textContent = "";
      $("catalog-time").textContent = "";
      $("catalog-time").removeAttribute("datetime");
      $("catalog-data").dataset.state = "";
      setMessage($("catalog-status"), "公開グラフを読み込んでいます…");
      for (const key of ["triples", "classes", "properties"]) $("catalog-" + key).textContent = "—";
      refreshCatalog();
    });
    function refreshWhenVisible() {
      if (!document.hidden && !controller && Date.now() - lastChecked >= 60000) refreshCatalog();
    }
    setInterval(refreshWhenVisible, 15000);
    document.addEventListener("visibilitychange", refreshWhenVisible);
    window.addEventListener("pageshow", (event) => { if (event.persisted && !controller) refreshCatalog(); });
    refreshCatalog();
  }

  if ($("browse-form")) {
    const parameters = new URLSearchParams(location.search);
    let search = (parameters.get("q") || "").slice(0, 128).trim();
    $("browse-query").value = search;
    if (["all", "class", "property"].includes(parameters.get("kind"))) $("browse-kind").value = parameters.get("kind");
    let kind = $("browse-kind").value;
    let graph = parameters.get("graph") || "";
    let namespace = parameters.get("namespace") || "";
    let selected = parameters.get("id") || "";
    const layout = $("resource-detail").parentElement;
    layout.classList.toggle("resource-first", Boolean(selected && !namespace && !search && kind === "all"));
    let offset = 0;
    let refreshController;
    let detailController;
    let busy = false;
    let hasMore = false;

    function syncURL() {
      const p = new URLSearchParams();
      if (search) p.set("q", search);
      if (kind !== "all") p.set("kind", kind);
      if (graph && graph !== "default") p.set("graph", graph);
      if (namespace) p.set("namespace", namespace);
      if (selected) p.set("id", selected);
      history.replaceState(null, "", location.pathname + (p.size ? "?" + p : ""));
    }
    function browseLink(id, text) {
      const link = element("a", text);
      link.href = "/explore/?" + new URLSearchParams({ graph, id });
      link.addEventListener("click", (event) => {
        if (event.ctrlKey || event.metaKey || event.shiftKey || event.altKey || event.button) return;
        event.preventDefault();
        selected = id;
        syncURL();
        showDetail(true);
      });
      return link;
    }
    async function showDetail(focus = false) {
      detailController?.abort();
      if (!selected) return;
      const controller = detailController = new AbortController();
      $("resource-title").textContent = selected;
      $("resource-permalink").href = exploreURL({ graph, id: selected });
      $("resource-permalink").hidden = false;
      $("resource-properties").replaceChildren();
      $("resource-time").textContent = "";
      setMessage($("resource-hint"), "プロパティを読み込んでいます…");
      if (focus) $("resource-detail").focus({ preventScroll: false });
      try {
        const data = await request("resource?" + new URLSearchParams({ graph, id: selected }), { signal: controller.signal });
        if (controller.signal.aborted) return;
        const properties = $("resource-properties");
        for (const item of data.properties) {
          const term = element("dt", "");
          term.append(browseLink(item.p, item.p));
          const value = element("dd", "");
          const clipped = Number(item.length) > data.value_char_limit;
          if (item.kind === "iri" && !clipped) {
            const id = item.value;
            value.append(browseLink(id, id));
          } else value.append(element("span", item.value));
          if (item.kind === "bnode") value.append(element("small", "匿名ノード。この値には共有できる IRI がありません。"));
          if (item.lang) value.append(element("small", "言語: " + item.lang));
          if (item.datatype) value.append(element("small", "データ型: " + item.datatype));
          if (clipped) value.append(element("small", `先頭${data.value_char_limit.toLocaleString()}文字を表示（全${Number(item.length).toLocaleString()}文字）`));
          properties.append(term, value);
        }
        setMessage($("resource-hint"), data.truncated ? "先頭100件のプロパティ値を表示しています。" : `${data.properties.length}件のプロパティ値。` + (data.properties.length ? "リンクから関係をたどれます。" : "このグラフには、この識別子を主語とするデータがありません。"));
        $("resource-time").textContent = "取得: " + timestamp(data.observed_at);
      } catch (error) {
        if (!controller.signal.aborted) setMessage($("resource-hint"), fallbackError(error), true);
      }
    }
    async function refresh() {
      let scopeName = namespace ? shortName(namespace) : "公開グラフ全体";
      $("browse-scope-name").textContent = scopeName;
      $("browse-namespace").textContent = namespace;
      $("browse-namespace").hidden = !namespace;
      $("browse-clear-namespace").hidden = !namespace;
      $("browse-search-all").hidden = true;
      $("browse-pager").hidden = true;
      $("browse-submit").textContent = namespace ? "範囲内を検索" : "検索";
      refreshController?.abort();
      const controller = refreshController = new AbortController();
      busy = true;
      hasMore = false;
      $("browse-prev").disabled = true;
      $("browse-next").disabled = true;
      $("resource-list").replaceChildren();
      $("browse-page").textContent = "";
      $("live-time").textContent = "";
      setMessage($("browse-message"), namespace ? `${scopeName} 内を検索しています…` : "公開グラフ全体を検索しています…");
      setMessage($("live-status"), "現在のデータを確認しています…");
      try {
        // Sequential requests also keep ordinary page use below the public
        // concurrency limit; each observation has its own timestamp.
        const status = await request("status" + (graph ? "?" + new URLSearchParams({ graph }) : ""), { signal: controller.signal });
        if (controller.signal.aborted) return;
        graph = status.graph;
        $("browse-graph").replaceChildren(...status.graphs.map((id) => {
          const option = element("option", id === "default" ? "既定のグラフ" : id);
          option.value = id;
          return option;
        }));
        $("browse-graph").value = graph;
        setMessage($("live-status"), `${status.triples.toLocaleString()} トリプル · 現在の公開グラフ`);
        $("live-time").textContent = "件数の確認: " + timestamp(status.observed_at) + " · 本体 " + status.engine_version;
        const detail = selected ? showDetail() : null;
        const query = new URLSearchParams({ graph, q: search, kind, offset });
        if (namespace) query.set("namespace", namespace);
        const data = await request("resources?" + query, { signal: controller.signal });
        if (controller.signal.aborted) return;
        if (namespace && data.namespace_label) {
          scopeName = data.namespace_label;
          $("browse-scope-name").textContent = scopeName;
        }
        for (const item of data.items) {
          const row = document.createElement("li");
          row.append(browseLink(item.id, item.label || item.id));
          if (item.label) row.append(element("code", item.id));
          $("resource-list").append(row);
        }
        hasMore = data.has_more && offset < 10000;
        const range = data.items.length ? `${offset + 1}–${offset + data.items.length}件目` : "該当なし";
        const summary = namespace ? `${scopeName} 内の結果 ${data.items.length ? range : "0件"}` : range;
        setMessage($("browse-message"), `${summary} · 取得: ${timestamp(data.observed_at)}` + (data.has_more && !hasMore ? "。検索語でさらに絞り込んでください。" : ""));
        $("browse-page").textContent = range;
        $("browse-pager").hidden = offset === 0 && !hasMore;
        $("browse-search-all").hidden = !namespace || data.items.length > 0 || offset > 0;
        await detail;
      } catch (error) {
        if (!controller.signal.aborted) {
          setMessage($("browse-message"), fallbackError(error), true);
          setMessage($("live-status"), "最新の取得に失敗しました。再度更新してください。", true);
        }
      } finally {
        if (refreshController === controller) {
          busy = false;
          $("browse-prev").disabled = offset === 0;
          $("browse-next").disabled = !hasMore;
        }
      }
    }
    function submitSearch() {
      search = $("browse-query").value.trim();
      kind = $("browse-kind").value;
      graph = $("browse-graph").value;
      offset = 0;
      selected = "";
      detailController?.abort();
      layout.classList.remove("resource-first");
      $("resource-title").textContent = "リソースを選択";
      $("resource-properties").replaceChildren();
      $("resource-time").textContent = "";
      $("resource-permalink").hidden = true;
      $("resource-permalink").removeAttribute("href");
      setMessage($("resource-hint"), "一覧からリソースを選ぶと、プロパティと値を表示します。");
      syncURL();
      refresh();
    }
    function searchAll() {
      namespace = "";
      submitSearch();
      $("browse-query").focus();
    }
    $("browse-form").addEventListener("submit", (event) => {
      event.preventDefault();
      submitSearch();
    });
    $("browse-clear-namespace").addEventListener("click", searchAll);
    $("browse-search-all").addEventListener("click", searchAll);
    $("browse-prev").addEventListener("click", () => { offset = Math.max(0, offset - 25); refresh(); });
    $("browse-next").addEventListener("click", () => { offset += 25; refresh(); });
    $("live-refresh").addEventListener("click", refresh);
    setInterval(() => { if ($("auto-refresh").checked && !document.hidden && !busy) refresh(); }, 15000);
    window.addEventListener("pagehide", () => { refreshController?.abort(); detailController?.abort(); });
    window.addEventListener("pageshow", (event) => { if (event.persisted) refresh(); });
    refresh();
  }

  if ($("workbench-form")) {
    const limit = 64 * 1024;
    const bytes = () => new TextEncoder().encode($("rdf-input").value).length;
    const count = () => { $("input-size").textContent = `${bytes().toLocaleString()} / 65,536 bytes`; };
    let controller;
    let lastResult;
    let cancelRequested = false;
    const sample = '@prefix ex: <https://example.org/> .\n@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\nex:Dog rdfs:subClassOf ex:Animal .\nex:Fido a ex:Dog .\n';
    const controls = [...$("workbench-form").querySelectorAll("input, select, textarea, button")].filter((node) => node.id !== "cancel-job");
    function toggleOptions() {
      $("reason-options").hidden = $("operation").value !== "reason";
      $("convert-options").hidden = $("operation").value !== "convert";
    }
    function resetResult() {
      lastResult = null;
      $("job-result").hidden = true;
      $("rdf-output").value = "";
      $("job-report").textContent = "";
      $("report-details").open = false;
    }
    $("load-example").addEventListener("click", () => { $("rdf-input").value = sample; $("input-format").value = "turtle"; count(); });
    $("rdf-input").addEventListener("input", count);
    $("operation").addEventListener("change", toggleOptions);
    $("input-file").addEventListener("change", async () => {
      const file = $("input-file").files[0];
      if (!file) return;
      if (file.size > limit) { setMessage($("job-message"), "ファイルは64 KiB以内にしてください。", true); return; }
      try {
        $("rdf-input").value = await file.text();
        $("input-format").value = file.name.toLowerCase().endsWith(".nt") ? "ntriples" : "turtle";
        count();
        setMessage($("job-message"), "ファイルをブラウザで開きました。「実行」でサーバーへ送信します。");
      } catch { setMessage($("job-message"), "ファイルを読み取れませんでした。", true); }
    });
    $("cancel-job").addEventListener("click", () => { cancelRequested = true; controller?.abort(); });
    $("workbench-form").addEventListener("submit", async (event) => {
      event.preventDefault();
      if (controller) return;
      resetResult();
      if (!$("rdf-input").value.trim() || bytes() > limit) { setMessage($("job-message"), "空でないRDFを64 KiB以内で入力してください。", true); return; }
      const input = { operation: $("operation").value, content: $("rdf-input").value, format: $("input-format").value };
      if (input.operation === "convert") input.to = $("output-format").value;
      if (input.operation === "reason") input.profile = $("reason-profile").value;
      controls.forEach((node) => { node.disabled = true; });
      $("cancel-job").hidden = false;
      cancelRequested = false;
      controller = new AbortController();
      const timer = setTimeout(() => controller?.abort(), 20000);
      setMessage($("job-message"), "専用の一時ストアで計算しています…");
      try {
        const data = await request("calculate", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(input), signal: controller.signal });
        lastResult = data;
        const report = { ...data.report };
        delete report.content;
        const warnings = [];
        if (report.complete === false || report.scope?.complete === false || report.truncated === true || report.fixpoint_reached === false) warnings.push("結果は部分的です。診断レポートの完了条件を確認してください。");
        if (report.exports_fewer_triples_than_read || report.constructs_not_exported?.length || report.constructs_not_round_trippable?.length || report.unsupported_constructs?.length || report.unsupported_features?.length || report.skipped?.length) warnings.push("未対応または変換されなかった構文があります。診断レポートを確認してください。");
        $("job-summary").textContent = `${data.input_triples.toLocaleString()}トリプルを入力。` + (data.valid ? "構文検証に合格しました。" : "計算結果を受け取りました。") + warnings.join(" ");
        $("job-summary").classList.toggle("status-error", warnings.length > 0);
        $("job-scope").textContent = "このリクエストだけの一時ストアで実行。共有データの変更なし。完了: " + timestamp(new Date()) + " · 本体 " + data.engine_version;
        $("rdf-output").hidden = $("output-label").hidden = typeof data.content !== "string";
        $("rdf-output").value = data.content || "";
        $("job-report").textContent = JSON.stringify({ ...data, content: undefined, report: data.report ? report : undefined }, null, 2);
        $("report-details").open = warnings.length > 0 || typeof data.content !== "string";
        $("download-result").hidden = false;
        $("job-result").hidden = false;
        setMessage($("job-message"), warnings.length ? "計算が終了しました。結果に注意事項があります。" : "計算が終了しました。下に結果を表示しています。");
      } catch (error) {
        setMessage($("job-message"), error.name === "AbortError" ? (cancelRequested ? "中止しました。完全な計算結果はありません。" : "応答が時間内に届きませんでした。入力を小さくして再実行してください。") : fallbackError(error), true);
      } finally {
        clearTimeout(timer);
        controller = null;
        controls.forEach((node) => { node.disabled = false; });
        $("cancel-job").hidden = true;
      }
    });
    $("download-result").addEventListener("click", () => {
      if (!lastResult) return;
      const extensions = { turtle: "ttl", ntriples: "nt", rdfxml: "rdf", nquads: "nq", trig: "trig", jsonld: "jsonld", ofn: "ofn" };
      const hasContent = typeof lastResult.content === "string";
      const blob = new Blob([hasContent ? lastResult.content : JSON.stringify(lastResult, null, 2)], { type: "text/plain;charset=utf-8" });
      const url = URL.createObjectURL(blob);
      const link = document.createElement("a");
      link.href = url;
      link.download = "ontology-result." + (hasContent ? extensions[lastResult.format] || "txt" : "json");
      document.body.append(link);
      link.click();
      link.remove();
      setTimeout(() => URL.revokeObjectURL(url), 1000);
    });
    window.addEventListener("pagehide", () => controller?.abort());
    toggleOptions();
    count();
  }
})();
