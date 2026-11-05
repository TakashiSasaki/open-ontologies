#!/usr/bin/env python3
"""Generate, validate, locally record and optionally publish an RDF website.

Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
"""
import argparse
from collections import defaultdict
from datetime import datetime, timezone
import fcntl
import hashlib
from html import escape
from html.parser import HTMLParser
import importlib.metadata
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
from urllib.parse import urlsplit, unquote
from urllib.request import Request, urlopen
import xml.etree.ElementTree as ET

from pyoxigraph import (BlankNode, CanonicalizationAlgorithm, Dataset, DefaultGraph,
                       Literal, NamedNode, RdfFormat, parse, serialize)
from record_export import record

ROOT = Path(__file__).resolve().parents[1]
RDF = 'http://www.w3.org/1999/02/22-rdf-syntax-ns#'
RDFS = 'http://www.w3.org/2000/01/rdf-schema#'
GENERATOR_PATHS = ['scripts/export_web.py', 'scripts/record_export.py', 'export-assets',
                   'requirements-export.txt', 'LICENSE']


def sha(data):
    return hashlib.sha256(data).hexdigest()


def json_bytes(obj):
    return (json.dumps(obj, ensure_ascii=False, indent=2, sort_keys=True) + '\n').encode()


def git(repo, *args):
    return subprocess.check_output(['git', '-C', str(repo), *args], stderr=subprocess.PIPE)


def graph_name(node):
    return 'default' if isinstance(node, DefaultGraph) else str(node)


def graph_key(name):
    return 'default' if name == 'default' else sha(name.encode())


def nq_bytes(quads):
    return ''.join(sorted(str(q) + ' .\n' for q in quads)).encode()


def fetch_json(url, body=None, *, max_bytes=67108864, timeout=60):
    request = Request(url, data=json.dumps(body).encode() if body is not None else None,
                      headers={'Content-Type': 'application/json', 'Accept': 'application/json'})
    with urlopen(request, timeout=timeout) as response:
        raw = response.read(max_bytes + 1)
    if len(raw) > max_bytes:
        raise ValueError('Backend response exceeds max_response_bytes; nothing published')
    result = json.loads(raw)
    if not isinstance(result, dict) or 'error' in result:
        raise ValueError('Backend returned an invalid/error JSON response')
    return result


def validate_config(config):
    NamedNode(config['base_url'])
    base = urlsplit(config['base_url'])
    if base.scheme != 'https' or not base.netloc or base.query or base.fragment or base.username:
        raise ValueError('base_url must be an absolute HTTPS URL without query/credentials')
    if not base.path.endswith('/') or base.path == '/' or '..' in base.path or '%' in base.path:
        raise ValueError('base_url must specify a safe subdirectory ending in /')
    graphs = config['graphs']
    if not isinstance(graphs, list) or not graphs or len(graphs) != len(set(graphs)):
        raise ValueError('graphs must explicitly list default and/or named graph IRIs')
    for name in graphs:
        if name != 'default':
            NamedNode(name)  # validates the IRI, preventing query injection
    for limit in ['max_response_bytes', 'max_output_bytes', 'max_quads', 'timeout_seconds', 'canonicalization_seconds']:
        if int(config.get(limit, 60)) <= 0:
            raise ValueError(f'{limit} must be positive')
    # This is an operator command, never a public fetch API. Disallow remote or
    # credential-bearing backends; credentials do not belong in public output.
    backend = urlsplit(config['backend_url'])
    if backend.scheme != 'http' or backend.hostname not in ('127.0.0.1', 'localhost', '::1'):
        raise ValueError('backend_url must be a loopback HTTP endpoint')
    if backend.username or backend.password or backend.query or backend.fragment:
        raise ValueError('backend_url must not contain credentials/query/fragment')


def query_for(graphs):
    parts = []
    if 'default' in graphs:
        parts.append('{ ?s ?p ?o }')
    named = ' '.join(str(NamedNode(g)) for g in graphs if g != 'default')
    if named:
        parts.append('{ VALUES ?g { ' + named + ' } GRAPH ?g { ?s ?p ?o } }')
    return 'SELECT ?s ?p ?o ?g WHERE { ' + ' UNION '.join(parts) + ' }'


def rows_to_quads(result, config):
    if set(result.get('variables', [])) != {'s', 'p', 'o', 'g'}:
        raise ValueError('Unexpected SELECT variables')
    rows = result.get('results')
    if not isinstance(rows, list) or len(rows) > config.get('max_quads', 200000):
        raise ValueError('Missing results or max_quads exceeded')
    lines = []
    for row in rows:
        if not isinstance(row, dict) or not {'s', 'p', 'o'} <= row.keys() <= {'s', 'p', 'o', 'g'}:
            raise ValueError('Incomplete SELECT row')
        if not all(isinstance(value, str) and '\n' not in value and '\r' not in value
                   for value in row.values()):
            raise ValueError('Unexpected RDF term encoding')
        lines.append(' '.join(row[k] for k in ['s', 'p', 'o', 'g'] if k in row) + ' .\n')
    quads = list(parse(''.join(lines), RdfFormat.N_QUADS))
    if len(quads) != len(rows) or len(set(quads)) != len(quads):
        raise ValueError('Row/quad mismatch or duplicate quads')
    selected = {'default' if g == 'default' else str(NamedNode(g)) for g in config['graphs']}
    if any(graph_name(q.graph_name) not in selected for q in quads):
        raise ValueError('Backend returned an unselected graph')
    return quads


def canonicalize(quads, seconds):
    # The native library may spend exponential time on symmetric blank nodes.
    # Bound it in a separate process; timeout never replaces a public snapshot.
    with tempfile.TemporaryDirectory(prefix='rdf-canonical-') as tmp:
        source, dest = Path(tmp) / 'input.nq', Path(tmp) / 'output.nq'
        source.write_bytes(nq_bytes(quads))
        subprocess.run([sys.executable, str(Path(__file__).resolve()), '_canonicalize',
                        str(source), str(dest)], check=True, timeout=seconds,
                       stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        return list(parse(dest.read_bytes(), RdfFormat.N_QUADS))


def short(node):
    if isinstance(node, NamedNode):
        return unquote(node.value.rsplit('#', 1)[-1].rstrip('/').rsplit('/', 1)[-1]) or node.value
    return str(node)


def namespace(node):
    if not isinstance(node, NamedNode):
        return 'Blank nodes'
    iri = node.value
    return iri.rsplit('#', 1)[0] + '#' if '#' in iri else iri.rsplit('/', 1)[0] + '/'


def namespace_title(ns):
    return {'http://www.w3.org/2000/01/rdf-schema#': 'RDF Schema (RDFS)',
            'http://www.w3.org/ns/prov#': 'PROV',
            'http://xmlns.com/foaf/0.1/': 'FOAF',
            'https://schema.org/': 'Schema.org',
            'https://saref.etsi.org/core/': 'SAREF',
            'http://www.co-ode.org/ontologies/pizza/pizza.owl#': 'Pizza ontology'}.get(ns, ns)


def literal_label(quads, predicate):
    values = [q.object for q in quads if q.predicate.value == predicate and isinstance(q.object, Literal)]
    values.sort(key=lambda v: (0 if v.language == 'ja' else 1 if v.language == 'en' else 2, str(v)))
    return values[0].value if values else None


class Links(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.links = []
        self.ids = set()

    def handle_starttag(self, tag, attrs):
        for key, value in attrs:
            if key == 'id':
                if value in self.ids:
                    raise ValueError(f'Duplicate HTML id: {value}')
                self.ids.add(value)
            if key in ('href', 'src') and value:
                self.links.append(value)


def validate_output(directory, base_url):
    manifest = json.loads((directory / 'manifest.json').read_bytes())
    expected = set(manifest['files']) | {'manifest.json'}
    actual = {str(p.relative_to(directory)) for p in directory.rglob('*') if p.is_file()}
    if actual != expected or any(p.is_symlink() for p in directory.rglob('*')):
        raise ValueError('Unexpected/missing output files or symlink')
    for name, digest in manifest['files'].items():
        path = directory / name
        if not path.resolve().is_relative_to(directory.resolve()) or sha(path.read_bytes()) != digest:
            raise ValueError(f'Output hash mismatch: {name}')
    dataset = list(parse((directory / 'data/dataset.nq').read_bytes(), RdfFormat.N_QUADS))
    if len(dataset) != manifest['quads'] or sha(nq_bytes(dataset)) != manifest['dataset_sha256']:
        raise ValueError('Dataset count/digest mismatch')
    merged = []
    for graph in manifest['graphs']:
        quads = list(parse((directory / graph['nquads']).read_bytes(), RdfFormat.N_QUADS))
        turtle = list(parse((directory / graph['turtle']).read_bytes(), RdfFormat.TURTLE))
        if len(quads) != graph['quads'] or {q.triple for q in turtle} != {q.triple for q in quads}:
            raise ValueError('Per-graph RDF round-trip mismatch')
        merged.extend(quads)
    if set(merged) != set(dataset):
        raise ValueError('Graph exports do not reconstruct the full dataset')
    base_path = urlsplit(base_url).path
    id_cache = {}
    for page in directory.rglob('*.html'):
        parser = Links()
        parser.feed(page.read_text())
        for href in parser.links:
            url = urlsplit(href)
            if url.scheme or url.netloc or href.startswith('#') or url.path in (
                    '/', '/favicon.svg', '/guide/', '/tools/', '/status/', '/updates/'):
                continue
            if not url.path.startswith(base_path):
                raise ValueError(f'Link escapes export subdirectory: {href}')
            relative = unquote(url.path[len(base_path):])
            target = directory / relative
            if not target.resolve().is_relative_to(directory.resolve()):
                raise ValueError('Unsafe link path')
            if url.path.endswith('/'):
                target /= 'index.html'
            if not target.is_file():
                raise ValueError(f'Broken internal link in {page.name}: {href}')
            if url.fragment and target.suffix == '.html':
                if target not in id_cache:
                    target_parser = Links()
                    target_parser.feed(target.read_text())
                    id_cache[target] = target_parser.ids
                if unquote(url.fragment) not in id_cache[target]:
                    raise ValueError(f'Broken fragment link: {href}')
    ns = '{http://www.sitemaps.org/schemas/sitemap/0.9}'
    for sitemap_path in [directory / 'sitemap.xml', *sorted((directory / 'sitemaps').glob('*.xml'))]:
        sitemap = ET.parse(sitemap_path)
        locations = sitemap.findall('.//' + ns + 'loc')
        if len(locations) > 50000 or sitemap_path.stat().st_size > 50 * 1024 * 1024:
            raise ValueError('Sitemap exceeds protocol limits')
        for loc in locations:
            if not loc.text.startswith(base_url):
                raise ValueError('Sitemap URL escapes export base')
            name = loc.text[len(base_url):] or 'index.html'
            if not (directory / name).is_file():
                raise ValueError('Sitemap refers to a missing page')
    return manifest


def generate(quads, dest, config, *, source_version, generator, previous=None):
    base_url = config['base_url']
    base = urlsplit(base_url).path
    by_graph, outgoing, incoming = defaultdict(list), defaultdict(list), defaultdict(list)
    for q in sorted(quads, key=str):
        graph = graph_name(q.graph_name)
        by_graph[graph].append(q)
        outgoing[graph, q.subject].append(q)
        if isinstance(q.object, (NamedNode, BlankNode)):
            incoming[graph, q.object].append(q)
    pages = {key: 'terms/' + sha((key[0] + '\0' + str(key[1])).encode()) + '.html' for key in outgoing}
    digest = sha(nq_bytes(quads))
    identity = {'dataset_sha256': digest, 'source_version': source_version, 'generator': generator,
                'base_url': base_url, 'selected_graphs': config['graphs'],
                'pyoxigraph': importlib.metadata.version('pyoxigraph')}
    previous_manifest = {}
    if previous and (previous / 'manifest.json').is_file():
        previous_manifest = validate_output(previous, base_url)
    stamp = previous_manifest.get('exported_at') if previous_manifest.get('identity') == identity else None
    stamp = stamp or datetime.now(timezone.utc).isoformat(timespec='seconds')
    output_bytes = 0

    def put(name, data):
        nonlocal output_bytes
        data = data.encode() if isinstance(data, str) else data
        output_bytes += len(data)
        if output_bytes > config.get('max_output_bytes', 268435456):
            raise ValueError('max_output_bytes exceeded; nothing recorded or published')
        path = dest / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)

    def url(name=''):
        return base + name

    def link(name, text):
        return f'<a href="{escape(url(name), quote=True)}">{escape(text)}</a>'

    def term(node, graph):
        if isinstance(node, Literal):
            return '<span class="literal">' + escape(str(node)) + '</span>'
        if (graph, node) in pages:
            return link(pages[graph, node], short(node))
        if isinstance(node, NamedNode) and urlsplit(node.value).scheme in ('http', 'https'):
            return f'<a href="{escape(node.value, quote=True)}" rel="noopener noreferrer">{escape(short(node))}</a>'
        return '<code>' + escape(str(node)) + '</code>'

    def page(name, title, body):
        put(name, f'''<!doctype html>
<html lang="ja"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>{escape(title)} — Open Ontologies</title>
<meta name="description" content="保存されているオントロジー・RDFデータをブラウザからたどる閲覧用スナップショット。">
<link rel="canonical" href="{escape(base_url + ('' if name == 'index.html' else name), quote=True)}">
<link rel="icon" href="/favicon.svg"><link rel="stylesheet" href="{url('assets/export.css')}">
<script src="{url('assets/search.js')}" defer></script></head>
<body><a class="skip" href="#main">本文へ</a><header><a class="brand" href="/">Open Ontologies</a>
<nav aria-label="メイン">{link('', 'データを閲覧')}{link('about.html', '出典とエクスポート情報')}<a href="/guide/">接続ガイド</a><a href="/tools/">ツール検索</a><a href="/status/">運用状況</a></nav></header>
<main id="main"><p class="eyebrow">ONTOLOGY EXPLORER</p><h1>{escape(title)}</h1>{body}</main>
<footer><p>閲覧用スナップショット。MCPのストアを変更する操作はありません。</p>
<p>Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) &lt;<a href="mailto:takashi316@gmail.com">takashi316@gmail.com</a>&gt;
(<a href="https://x.com/TakashiSasaki">https://x.com/TakashiSasaki</a>)</p>
<p>著作権表記はサイトコードと表示構成についてのものです。RDFデータの権利・利用条件は各出典に従います。</p></footer></body></html>''')

    assets = ROOT / 'export-assets'
    for name in ('export.css', 'search.js'):
        put('assets/' + name, (assets / name).read_bytes())
    put('assets/LICENSE.txt', (ROOT / 'LICENSE').read_bytes())
    put('data/dataset.nq', nq_bytes(quads))
    graph_records = []
    cards = []
    vocabulary_cards = []
    for graph, items in sorted(by_graph.items()):
        key = graph_key(graph)
        detail = f'graphs/{key}.html'
        nq, ttl = f'data/graphs/{key}.nq', f'data/graphs/{key}.ttl'
        put(nq, nq_bytes(items))
        # Per-graph Turtle deliberately omits only the graph container. The
        # associated N-Quads and manifest preserve its name and cross-graph IDs.
        put(ttl, serialize([q.triple for q in items], format=RdfFormat.TURTLE))
        title = 'デフォルトグラフ' if graph == 'default' else graph
        graph_records.append({'name': graph, 'quads': len(items), 'nquads': nq, 'turtle': ttl,
                              'sha256': sha(nq_bytes(items)), 'page': detail})
        groups = defaultdict(list)
        for g, subject in outgoing:
            if g == graph:
                groups[namespace(subject)].append(subject)
        sections = []
        for ns, subjects in sorted(groups.items(), key=lambda pair: (pair[0] == 'Blank nodes', pair[0])):
            entries = []
            for subject in sorted(subjects, key=str):
                facts = outgoing[graph, subject]
                label = literal_label(facts, RDFS + 'label') or short(subject)
                comment = literal_label(facts, RDFS + 'comment') or ''
                types = ', '.join(short(q.object) for q in facts if q.predicate.value == RDF + 'type')
                entries.append(f'<li data-search>{link(pages[graph, subject], label)}'
                               f'<span class="tag">{escape(types)}</span><p>{escape(comment)}</p>'
                               f'<code>{escape(str(subject))}</code></li>')
            anchor = 'ns-' + sha(ns.encode())
            if ns == 'Blank nodes':
                sections.append(f'<details class="namespace" id="{anchor}"><summary>構造を表す匿名ノード（{len(subjects)}件）</summary>'
                                '<p>制約やリストなどを表す、名前を持たないノードです。</p><ul class="terms">'
                                + ''.join(entries) + '</ul></details>')
            else:
                ns_title = namespace_title(ns)
                sections.append(f'<section class="namespace" id="{anchor}"><h2>{escape(ns_title)}</h2>'
                                f'<p class="muted"><code>{escape(ns)}</code> · {len(subjects)} 項目</p><ul class="terms">'
                                + ''.join(entries) + '</ul></section>')
                vocabulary_cards.append(f'<li>{link(detail + "#" + anchor, ns_title)}'
                                        f'<span class="tag">{len(subjects)} 項目</span><p><code>{escape(ns)}</code></p></li>')
        search = '<label class="search">項目を検索 <input type="search" data-filter placeholder="名前・IRI・説明で絞り込み"></label><p data-count role="status" aria-live="polite"></p>'
        page(detail, title, f'<p>{len(items)} クワッド · {sum(len(s) for s in groups.values())} 項目</p>'
             f'<p>{link(nq, "N-Quadsをダウンロード")} · {link(ttl, "Turtleをダウンロード")}</p>'
             + search + ''.join(sections))
        cards.append(f'<article class="card"><h2>{link(detail, title)}</h2>'
                     f'<p>{len(items)} クワッド · {len(groups)} 名前空間</p></article>')
    for (graph, subject), name in sorted(pages.items(), key=lambda item: item[1]):
        facts = outgoing[graph, subject]
        label = literal_label(facts, RDFS + 'label') or short(subject)
        comment = literal_label(facts, RDFS + 'comment') or ''
        blank_note = ('<p class="muted">匿名ノードの番号はこのスナップショット内の表示用です。'
                      'データの構造が変わると番号や閲覧URLも変わる場合があります。</p>'
                      if isinstance(subject, BlankNode) else '')
        rows = ''.join(f'<tr><th scope="row">{term(q.predicate, graph)}</th><td>{term(q.object, graph)}</td></tr>' for q in facts)
        reverse = ''.join(f'<li>{term(q.subject, graph)} → {term(q.predicate, graph)}</li>' for q in incoming[graph, subject])
        page(name, label, f'<p>{link("graphs/" + graph_key(graph) + ".html", "グラフに戻る")}</p>'
             f'<p class="iri"><code>{escape(str(subject))}</code></p>{blank_note}<p class="lead">{escape(comment)}</p>'
             '<h2>プロパティと値</h2><div class="table-wrap"><table><thead><tr><th>プロパティ</th><th>値</th></tr></thead>'
             f'<tbody>{rows}</tbody></table></div><h2>この項目への参照</h2>'
             + (f'<ul>{reverse}</ul>' if reverse else '<p>このグラフ内での参照はありません。</p>'))
    page('index.html', 'オントロジーとデータをたどる',
         '<p class="lead">クラス、プロパティ、データのつながりをブラウザから閲覧できます。</p>'
         '<p>保存されている内容のスナップショットです。各語彙の公式配布版全体を収録しているとは限りません。</p>'
         f'<div class="stats"><strong>{len(quads)}<small>クワッド</small></strong><strong>{len(by_graph)}<small>グラフ</small></strong>'
         f'<strong>{len(pages)}<small>項目</small></strong></div><h2>語彙・名前空間から探す</h2><ul class="vocabularies">'
         + ''.join(vocabulary_cards) + '</ul><h2>グラフとダウンロード</h2><div class="cards">' + ''.join(cards) + '</div>'
         f'<p>{link("data/dataset.nq", "全選択データをN-Quadsでダウンロード")} · {link("manifest.json", "出力マニフェスト")}</p>'
         f'<p class="muted">データ取得：<time>{escape(stamp)}</time></p>')
    ns_values = sorted({namespace(q.subject) for q in quads})
    source_list = ''.join('<li>' + (f'<a href="{escape(ns, quote=True)}" rel="noopener noreferrer">{escape(ns)}</a>'
                                  if urlsplit(ns).scheme in ('http', 'https') else escape(ns)) + '</li>' for ns in ns_values)
    license_rows = ''.join('<li>' + term(q.subject, graph_name(q.graph_name)) + ' — '
                           + term(q.predicate, graph_name(q.graph_name)) + ' — '
                           + term(q.object, graph_name(q.graph_name)) + '</li>' for q in quads
                           if any(word in q.predicate.value.lower() for word in ('license', 'rights', 'source', 'creator')))
    page('about.html', '出典とエクスポート情報',
         f'<dl><dt>取得日時（UTC）</dt><dd>{escape(stamp)}</dd><dt>Open Ontologies</dt><dd>{escape(source_version)}</dd>'
         f'<dt>データ SHA-256</dt><dd><code>{digest}</code></dd><dt>生成コード</dt><dd><code>{escape(generator)}</code></dd></dl>'
         '<h2>含まれている名前空間</h2><ul>' + source_list + '</ul>'
         '<p>名前空間へのリンクは識別子の参照先です。ここにあるデータはストアに格納された部分集合であり、'
         '公式配布版そのもの、または各提供者による承認を意味しません。</p>'
         '<h2>データの出典・利用条件</h2><p>元のRDFに含まれる出典・権利表記はダウンロードにも保持しています。'
         'サイトコードのMITライセンスを第三者のRDFデータへ一律に適用しません。</p>'
         + ('<ul>' + license_rows + '</ul>' if license_rows else '<p>今回のRDFには明示的なライセンス・出典述語がありません。再配布・利用時は各語彙の提供元の利用条件も確認してください。</p>')
         + f'<p>{link("manifest.json", "ファイル一覧とハッシュ")} · {link("data/dataset.nq", "N-Quads")} · {link("assets/LICENSE.txt", "サイトコードのMITライセンス")}</p>')
    urls = [''] + ['about.html'] + [g['page'] for g in graph_records] + sorted(pages.values())
    sitemap_ns = 'http://www.sitemaps.org/schemas/sitemap/0.9'
    sitemap = ET.Element('urlset' if len(urls) <= 40000 else 'sitemapindex', xmlns=sitemap_ns)
    for start in range(0, len(urls), 40000):
        chunk = sitemap if len(urls) <= 40000 else ET.Element('urlset', xmlns=sitemap_ns)
        for name in urls[start:start + 40000]:
            entry = ET.SubElement(chunk, 'url')
            ET.SubElement(entry, 'loc').text = base_url + name
        if chunk is not sitemap:
            filename = f'sitemaps/pages-{start // 40000 + 1:04d}.xml'
            put(filename, ET.tostring(chunk, encoding='utf-8', xml_declaration=True))
            entry = ET.SubElement(sitemap, 'sitemap')
            ET.SubElement(entry, 'loc').text = base_url + filename
    put('sitemap.xml', ET.tostring(sitemap, encoding='utf-8', xml_declaration=True))
    files = {str(p.relative_to(dest)): sha(p.read_bytes()) for p in sorted(dest.rglob('*')) if p.is_file()}
    manifest = {'format': 1, 'identity': identity, 'exported_at': stamp,
                'dataset_sha256': digest, 'quads': len(quads), 'subjects': len(pages),
                'graphs': graph_records, 'files': files}
    put('manifest.json', json_bytes(manifest))
    validate_output(dest, base_url)
    return manifest


def publish(repo, root, base_url, expected_commit=None):
    """Publish only committed content through a same-filesystem symlink swap."""
    if git(repo, 'status', '--porcelain', '--untracked-files=all').strip():
        raise ValueError('Refusing to publish a dirty history worktree')
    commit = git(repo, 'rev-parse', 'HEAD').decode().strip()
    if expected_commit and commit != expected_commit:
        raise ValueError('History changed concurrently; publication withheld')
    root.mkdir(parents=True, exist_ok=True)
    releases = root / 'releases'
    releases.mkdir(exist_ok=True)
    target = releases / commit
    tracked = {}
    # One Git process instead of one process per HTML file. Do not extract tar
    # paths or trust archive symlinks; explicitly copy only regular content.
    archive = git(repo, 'archive', '--format=tar', commit, 'content/')
    with tarfile.open(fileobj=io.BytesIO(archive), mode='r:') as tar:
        for member in tar:
            if member.isdir():
                continue
            if not member.isfile() or not member.name.startswith('content/'):
                raise ValueError('Unexpected archive entry')
            relative = member.name.removeprefix('content/')
            if '..' in Path(relative).parts or Path(relative).is_absolute():
                raise ValueError('Unsafe tracked path')
            tracked[relative] = tar.extractfile(member).read()
    if not tracked:
        raise ValueError('No committed export')
    if target.exists():
        validate_output(target, base_url)
        if {str(p.relative_to(target)): p.read_bytes() for p in target.rglob('*') if p.is_file()} != tracked:
            raise ValueError('Existing immutable release differs from Git')
    else:
        with tempfile.TemporaryDirectory(prefix='.release-', dir=root) as tmp:
            stage = Path(tmp) / 'content'
            stage.mkdir()
            for name, data in tracked.items():
                path = stage / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(data)
                path.chmod(0o644)
            validate_output(stage, base_url)
            stage.rename(target)
    link = root / '.current-next'
    if link.exists() or link.is_symlink():
        link.unlink()
    link.symlink_to(Path('releases') / commit, target_is_directory=True)
    os.replace(link, root / 'current')
    return commit


def run(config, input_file=None, report=None):
    validate_config(config)
    started = time.monotonic()
    history = Path(config['history_repo']).resolve()
    root = Path(config['publish_root']).resolve()
    lock = root.parent / (root.name + '.export.lock')
    lock.parent.mkdir(parents=True, exist_ok=True)
    with lock.open('a') as guard:
        fcntl.flock(guard, fcntl.LOCK_EX)
        if git(history, 'status', '--porcelain', '--untracked-files=all').strip():
            raise ValueError('History worktree has uncommitted changes')
        before = git(history, 'rev-parse', 'HEAD').decode().strip()
        if input_file:
            raw = Path(input_file).read_bytes()
            if len(raw) > config.get('max_response_bytes', 67108864):
                raise ValueError('Input file exceeds byte limit')
            quads = list(parse(raw, RdfFormat.N_QUADS))
            selected = {'default' if g == 'default' else str(NamedNode(g)) for g in config['graphs']}
            quads = [q for q in quads if graph_name(q.graph_name) in selected]
            version = 'file input'
        else:
            backend = config['backend_url'].rstrip('/')
            version = fetch_json(backend + '/health', max_bytes=16384)['version']
            result = fetch_json(backend + '/api/query', {'query': query_for(config['graphs'])},
                                max_bytes=config.get('max_response_bytes', 67108864),
                                timeout=config.get('timeout_seconds', 60))
            quads = rows_to_quads(result, config)
        if len(quads) > config.get('max_quads', 200000):
            raise ValueError('max_quads exceeded')
        if not quads and not config.get('allow_empty', False):
            raise ValueError('Empty export requires allow_empty=true; nothing published')
        quads = canonicalize(quads, config.get('canonicalization_seconds', 30))
        # Documentation/browser-test commits do not change rendered data.
        # Identify the latest commit touching the actual generator closure.
        revision = git(ROOT, 'log', '-1', '--format=%H', '--', *GENERATOR_PATHS).decode().strip()
        dirty = bool(git(ROOT, 'status', '--porcelain', '--untracked-files=all', '--', *GENERATOR_PATHS).strip())
        generator = '0.1.0+local.' + revision[:12] + ('.dirty' if dirty else '')
        with tempfile.TemporaryDirectory(prefix='ontology-web-', dir=root.parent) as tmp:
            dest = Path(tmp) / 'content'
            dest.mkdir()
            manifest = generate(quads, dest, config, source_version=version, generator=generator,
                                previous=history / 'content')
            old_files = {str(p.relative_to(history / 'content')): sha(p.read_bytes())
                         for p in (history / 'content').rglob('*') if p.is_file()}
            new_files = {str(p.relative_to(dest)): sha(p.read_bytes()) for p in dest.rglob('*') if p.is_file()}
            changed = sum(old_files.get(k) != v for k, v in new_files.items())
            removed = len(old_files.keys() - new_files.keys())
            recorded = record(history, dest)
            commit = publish(history, root, config['base_url'], expected_commit=recorded)
        result = {'commit': commit, 'previous_commit': before, 'new_commit': commit != before,
                  'quads': manifest['quads'], 'graphs': len(manifest['graphs']),
                  'subjects': manifest['subjects'], 'dataset_sha256': manifest['dataset_sha256'],
                  'changed_files': changed, 'removed_files': removed,
                  'elapsed_seconds': round(time.monotonic() - started, 3),
                  'verified_at': datetime.now(timezone.utc).isoformat(), 'base_url': config['base_url']}
        if report:
            Path(report).write_bytes(json_bytes(result))
        return result


def main():
    if len(sys.argv) == 4 and sys.argv[1] == '_canonicalize':
        dataset = Dataset(parse(Path(sys.argv[2]).read_bytes(), RdfFormat.N_QUADS))
        dataset.canonicalize(CanonicalizationAlgorithm.RDFC_1_0)
        Path(sys.argv[3]).write_bytes(nq_bytes(dataset))
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--config', required=True, type=Path)
    parser.add_argument('--input-nquads', type=Path, help='Use an offline RDF fixture instead of the live API')
    parser.add_argument('--report', type=Path, help='Private execution report outside the public content')
    args = parser.parse_args()
    print(json.dumps(run(json.loads(args.config.read_bytes()), args.input_nquads, args.report), ensure_ascii=False, indent=2))


if __name__ == '__main__':
    try:
        main()
    except (ValueError, SyntaxError, OSError, subprocess.SubprocessError, KeyError) as error:
        raise SystemExit(f'Export failed; inspect state before retrying: {error}') from error
