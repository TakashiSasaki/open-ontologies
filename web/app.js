/* Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki) */
"use strict";
const $ = (selector) => document.querySelector(selector);
const installButtons = document.querySelectorAll("#install-top, #install");
const installFooter = $("#install"), help = $("#install-help");
let installPrompt = null, prompting = false, appInstalled = false;
window.addEventListener("beforeinstallprompt", (event) => {
  if (appInstalled) return;
  event.preventDefault(); installPrompt = event;
  if (installFooter) installFooter.textContent = "アプリをインストール ＋";
});
function installed() {
  appInstalled = true;
  installPrompt = null;
  if (help?.open) help.close();
  for (const button of installButtons) {
    button.textContent = "追加済み ✓";
    button.disabled = true;
  }
}
if (window.matchMedia("(display-mode: standalone)").matches || navigator.standalone) installed();
window.addEventListener("appinstalled", installed);
async function requestInstall() {
  if (appInstalled || prompting) return;
  if (!installPrompt) { help?.showModal(); return; }
  const prompt = installPrompt;
  installPrompt = null;
  prompting = true;
  try {
    await prompt.prompt();
    await prompt.userChoice;
  } catch {
    if (!appInstalled) help?.showModal();
  } finally {
    prompting = false;
    if (!appInstalled && !installPrompt && installFooter) installFooter.textContent = "アプリとして追加 ＋";
  }
}
for (const button of installButtons) button.addEventListener("click", requestInstall);
$("#close-help")?.addEventListener("click", () => help.close());
const profileLabels = {core:"コア", full:"すべて", authoring:"作成・編集", validation:"検証", reasoning:"推論", data:"データ連携", contracts:"データ契約"};
const publicOrigin = "https://open-ontologies.moukaeritai.work";
const endpoint = (profile) => "/mcp" + (profile === "full" ? "" : "/" + profile);
let observation = null;
function updateEndpoint() {
  const select = $("#profile-select");
  if (!select) return;
  $("#endpoint").value = publicOrigin + endpoint(select.value);
  const n = observation?.profiles?.[select.value]?.tools;
  $("#profile-note").textContent = `${profileLabels[select.value]}${Number.isInteger(n) ? ` · 確認時 ${n}ツール` : ""}。接続先を変更すると公開されるツール一覧が変わります。`;
  $("#copy-status").textContent = "";
}
$("#profile-select")?.addEventListener("change", updateEndpoint);
$("#copy")?.addEventListener("click", async () => {
  const input = $("#endpoint"), status = $("#copy-status");
  try { await navigator.clipboard.writeText(input.value); status.textContent = "接続先URLをコピーしました。"; }
  catch { input.focus(); input.select(); status.textContent = "URLを選択しました。端末のコピー操作をご利用ください。"; }
});
const summaries = {
  onto_contract_save_draft: ["データ契約の下書きを保存", "語彙、SHACL、合成サンプルを公開下書きに登録します。改訂番号で並行編集を確認します。"],
  onto_contract_publish: ["データ契約の版を確定", "指定した下書きの改訂を、版固有の URL で取得できる確定版にします。"],
  onto_contract_search: ["語彙・データ契約を検索", "名前・定義・IRI で用語や契約を探し、出典や版を確認します。"],
  onto_contract_get: ["データ契約の定義を取得", "指定した版の語彙、SHACL、サンプルや、保存済みの更新記録を読みます。"],
  onto_contract_compare: ["データ契約の互換性を比較", "2つの版の RDF の差分を出し、同じサンプルを両方の SHACL で検証します。"],
  onto_status: ["サーバーの状態とバージョン", "本体・アダプターのバージョン、ストアの件数、追加機能の準備状況を確認します。"],
  onto_query: ["SPARQLで検索", "ストアのRDFデータをSPARQLで検索します。共有ストアの自動再読み込みが起こる場合があります。"],
  onto_load: ["オントロジーを読み込む", "ファイルやインラインのRDFをストアへ読み込みます。共有状態が変わります。"],
  onto_validate: ["構文を検査", "RDF/OWL文書の構文を検証します。小さなインライン入力の動作確認にも使えます。"],
  onto_convert: ["形式を変換", "RDF/OWLの形式を変換します。対応するインライン引数や出力形式はMCP定義を確認してください。"],
  onto_stats: ["件数や構造を調べる", "読み込まれたグラフの統計を確認します。"],
  onto_reason: ["ルールで推論", "RDFSやOWL-RLなどで関係を導きます。materializeを有効にするとストアへ結果を書き込みます。"],
  onto_classify_el: ["OWL 2 ELで分類", "クラスの包含関係を分類。ontology_turtle / graph_iriで範囲を指定し、max_secondsで時間を制限できます。"],
  onto_defects: ["構造上の欠陥を調べる", "循環や排他クラスの矛盾を検出します。大きなストアでは解析範囲を指定してください。"],
  onto_shacl: ["SHACLで制約検証", "必須項目、データ型、値の制約などを検証。外部検証器を使うモードは別途準備が必要です。"],
  onto_shacl_check: ["形状の事前チェック", "SHACL形状に含まれるプロパティやクラスの参照などを事前に点検します。"],
  onto_lint: ["記述の品質を点検", "ラベルや定義、プロパティの記述などの不足を調べます。"],
  onto_justify: ["推論の根拠を探す", "推論で得られた結論を支える公理を調べます。"],
  onto_align: ["語彙間の対応候補を探す", "類似性と構造から対応候補を提示します。根拠が少ない候補は確認対象。スコアは同値性の確率ではありません。"],
  onto_align_fuzzy: ["文字列の類似度で照合", "ラベルなどの曖昧一致を使い、対応候補を調べます。"],
  onto_marketplace: ["標準オントロジーを探す", "標準語彙のカタログを確認し、取得や読み込みを行います。操作により保存状態が変わります。"],
  onto_repo_list: ["保存領域を一覧", "設定されたオントロジーの参照先を確認します。"],
  onto_repo_load: ["保存領域から読み込む", "サーバーに設定された参照先からオントロジーをロードします。"],
  onto_save: ["ストアをファイルに保存", "RDFデータをサーバー側のファイルへ書き出します。パスはクライアント側のものではありません。"],
  onto_version: ["ラベル付きスナップショットを保存", "ストアの版を保存する書き込み操作です。ソフトウェアのバージョン照会にはonto_statusを使います。"],
  onto_history: ["保存した版の履歴を読む", "スナップショットの履歴を確認します。"],
  onto_diff: ["オントロジーを比較", "二つのRDFデータの差分を調べます。"],
  onto_ingest: ["CSVやJSONを取り込む", "表形式などのデータをRDFへ取り込みます。入力方法は最新の引数定義を確認してください。"],
  onto_module_extract: ["必要なモジュールを抽出", "指定した語彙を基点に、関連するオントロジーの部分を取り出します。"],
  onto_dl_check: ["記述論理で検査", "クラスの充足可能性や包含関係を調べます。"],
  onto_dl_explain: ["記述論理の判定を説明", "充足可能性などの判定と導出トレースを調べます。"],
  onto_clear: ["共有ストアを消去", "ストアを変更する操作です。ポリシーで拒否される場合があります。"],
  onto_policy_check: ["ポリシーの判定を確認", "指定した対象と操作に対する認可判定を確認します。"],
  onto_action_info: ["アクションの詳細を確認", "登録したアクションの前提条件や効果を調べます。"],
  onto_cache_list: ["保存済みキャッシュを一覧", "取得済みのオントロジーなど、保存されているキャッシュを確認します。"],
  onto_plan: ["アクションの計画を作る", "目標に向けた操作の計画を生成します。"],
  onto_search: ["意味で検索", "埋め込みモデルを使った検索。モデルの準備が必要です。"],
  onto_crosswalk: ["臨床コードを対応付け", "医療コード体系間の対応を調べます。追加のマッピングデータが必要です。"],
  onto_fol_prove: ["外部定理証明器で検査", "外部プローバーが必要です。点検時の準備状況は運用状況を確認してください。"],
  onto_plugin_list: ["Wasmプラグインを一覧", "配置済みのプラグインを確認します。"],
  onto_plugin_call: ["Wasmプラグインを実行", "追加プラグインを呼び出します。配置と入力の確認が必要です。"]
};
const modeLabels = {classical_planning:"古典プランナー",clinical_crosswalk:"臨床クロスウォーク用データ",external_fol:"外部FOLプローバー",external_smt:"外部SMTソルバー",proof_certification:"証明チェッカー",semantic_search:"埋め込みモデル",verified_shacl:"外部の検証済みSHACL評価器"};
function dateText(value) {
  const date = new Date(value);
  return Number.isFinite(date.getTime()) ? date.toLocaleString("ja-JP", {timeZone:"UTC",year:"numeric",month:"2-digit",day:"2-digit",hour:"2-digit",minute:"2-digit"}) + " UTC" : "未確認";
}
function safeToolName(name) { return typeof name === "string" && /^[a-z][a-z0-9_]{0,99}$/.test(name); }
function validateObservation(data) {
  if (data?.schema_version !== 1 || !["ok","failed"].includes(data.check)) throw new Error("Invalid record");
  if (!data.last_success_at && data.check === "failed") return data;
  if (!data.tools?.every(t => safeToolName(t.name) && typeof t.read_only === "boolean") || !data.profiles?.core?.names) throw new Error("Invalid catalogue");
  return data;
}
function renderTools() {
  const list = $("#tool-list");
  if (!list || !observation?.tools) return;
  const profile = $("#tool-profile").value, access = $("#tool-access").value;
  const query = $("#tool-search").value.toLocaleLowerCase().trim();
  const names = new Set(observation.profiles[profile]?.names || []);
  const visible = observation.tools.filter(t => names.has(t.name) &&
    (access === "all" || (access === "read") === t.read_only) &&
    (t.name + " " + (summaries[t.name] || []).join(" ")).toLocaleLowerCase().includes(query));
  const fragment = document.createDocumentFragment();
  for (const tool of visible) {
    const article = document.createElement("article"); article.className = "tool-card"; article.id = tool.name;
    const h = document.createElement("h2"), link = document.createElement("a"), code = document.createElement("code");
    code.textContent = tool.name; link.href = "#" + tool.name; link.append(code); h.append(link);
    const summary = summaries[tool.name];
    const title = document.createElement("p"); title.textContent = summary?.[0] || tool.name.replace(/^onto_/, "").replaceAll("_", " ");
    const description = document.createElement("p"); description.textContent = summary?.[1] || "詳しい用途と引数は、MCPクライアントに表示される最新のツール定義を確認してください。";
    const tag = document.createElement("span"); tag.className = "tag" + (tool.read_only ? "" : " write");
    tag.textContent = tool.read_only ? "読み取り専用の注釈あり" : "変更の可能性・注釈なし";
    article.append(h, title, description, tag); fragment.append(article);
  }
  list.replaceChildren(fragment);
  $("#tool-count").textContent = `${visible.length}件を表示 / ${names.size}件（${profileLabels[profile]}） · 全公開 ${observation.tools.length}件`;
  $("#tool-empty").hidden = visible.length !== 0;
  if ($("#tool-expand")) $("#tool-expand").hidden = profile === "full";
  const url = new URL(location.href);
  for (const [key,value,defaultValue] of [["set",profile,"core"],["q",$("#tool-search").value,""],["access",access,"all"]]) {
    if (value === defaultValue) url.searchParams.delete(key); else url.searchParams.set(key,value);
  }
  history.replaceState(null, "", url);
}
if ($("#tool-search")) {
  const params = new URLSearchParams(location.search), hash = location.hash.slice(1);
  if (profileLabels[params.get("set")]) $("#tool-profile").value = params.get("set");
  if (["all","read","other"].includes(params.get("access"))) $("#tool-access").value = params.get("access");
  $("#tool-search").value = params.get("q") || "";
  // Stable tool links also work when a tool is outside the default core profile.
  if (safeToolName(hash) && !params.has("q")) { $("#tool-profile").value = "full"; $("#tool-search").value = hash; }
  for (const selector of ["#tool-search","#tool-profile","#tool-access"]) $(selector).addEventListener(selector === "#tool-search" ? "input" : "change", renderTools);
  $("#tool-expand")?.addEventListener("click", () => { $("#tool-profile").value = "full"; renderTools(); });
}
function renderObservation(data, fetchFailed = false) {
  const successDate = data?.last_success_at && new Date(data.last_success_at);
  const age = successDate ? Date.now() - successDate.getTime() : Infinity;
  const fresh = !fetchFailed && data?.check === "ok" && age >= -60000 && age <= 15*60*1000;
  const message = fetchFailed ? "最新の記録を取得できません。オンラインで再確認してください。" :
    !data?.last_success_at ? "現在の状態を確認できていません。" :
    fresh ? "確認時、MCPの基本応答は正常でした。" : "最新の状態は未確認です。下の値は前回の確認記録です。";
  for (const el of document.querySelectorAll("[data-check]")) { el.textContent = message; el.dataset.tone = fresh ? "ok" : "warn"; }
  for (const el of document.querySelectorAll("[data-checked]")) el.textContent = data?.last_success_at ? `最終成功: ${dateText(data.last_success_at)}${fresh ? " · 約5分間隔で確認" : " · 現在の稼働を保証する値ではありません"}` : "確認記録を取得できていません。";
  if (!data?.last_success_at) {
    for (const el of document.querySelectorAll("[data-field]")) el.textContent = "未確認";
    if ($("#tool-list")) $("#tool-list").replaceChildren();
    return;
  }
  for (const el of document.querySelectorAll("[data-field]")) {
    const value = el.dataset.field.split(".").reduce((obj,key) => obj?.[key], data);
    el.textContent = value == null ? "未確認" : el.hasAttribute("data-number") ? Number(value).toLocaleString("ja-JP") : el.hasAttribute("data-date") ? dateText(value) : Array.isArray(value) ? value.join(", ") : String(value);
  }
  for (const el of document.querySelectorAll("[data-export-time]")) el.textContent = `閲覧用データの作成: ${dateText(data.export?.exported_at)}`;
  if ($("#inventory-time")) $("#inventory-time").textContent = data.optional?.checked_at ? `追加依存の点検: ${dateText(data.optional.checked_at)}（定期確認とは別の構成点検記録）` : "追加依存の点検記録は未確認です。";
  if ($("#optional-modes")) {
    const fragment = document.createDocumentFragment();
    for (const [key,label] of Object.entries(modeLabels)) {
      const row = document.createElement("tr"), th = document.createElement("th"), td = document.createElement("td");
      th.scope = "row"; th.textContent = label;
      td.textContent = ({missing:"未配置（点検した既定の場所）",available:"配置を確認（実行成功は別途確認）"})[data.optional?.modes?.[key]] || "未確認";
      row.append(th,td); fragment.append(row);
    }
    $("#optional-modes").replaceChildren(fragment);
  }
  updateEndpoint(); renderTools();
}
let fetching = false;
async function refreshObservation() {
  if (fetching) return; fetching = true;
  if ($("#refresh-status")) $("#refresh-status").disabled = true;
  try {
    const response = await fetch("/service.json", {cache:"no-store", signal:AbortSignal.timeout(10000)});
    if (!response.ok) throw new Error("Record unavailable");
    observation = validateObservation(await response.json()); renderObservation(observation);
    if ($("#tool-count") && !observation.tools) $("#tool-count").textContent = "カタログは未取得です。オンラインで再確認してください。";
  } catch {
    renderObservation(observation,true);
    if ($("#tool-count") && !observation?.tools) $("#tool-count").textContent = "カタログを取得できません。オンラインでページを再読み込みしてください。";
  } finally { fetching = false; if ($("#refresh-status")) $("#refresh-status").disabled = false; }
}
$("#refresh-status")?.addEventListener("click", refreshObservation);
if (document.querySelector("[data-checked],#tool-list")) {
  refreshObservation(); setInterval(() => { if (!document.hidden) refreshObservation(); }, 5*60*1000);
}
if ("serviceWorker" in navigator) window.addEventListener("load", () => {
  navigator.serviceWorker.register("/sw.js", {scope:"/",updateViaCache:"none"}).catch(() => {});
});
