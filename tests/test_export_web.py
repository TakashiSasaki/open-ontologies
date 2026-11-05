"""Boundary tests for the export/record/publish transaction, using isolated data.

Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
"""
from contextlib import redirect_stdout
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'scripts'))
import export_web as export


FIXTURE = '''<https://example.org/Cell> <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <http://www.w3.org/2002/07/owl#Class> .
<https://example.org/Cell> <http://www.w3.org/2000/01/rdf-schema#label> "細胞"@ja .
<https://example.org/Cell> <http://www.w3.org/2000/01/rdf-schema#comment> "<script>alert(1)</script>" .
<https://example.org/Cell> <https://example.org/link> <javascript:alert(1)> .
<https://example.org/Cell> <https://example.org/path> <file:///data/biology/cell.ttl> .
<https://example.org/Cell> <https://example.org/restriction> _:restriction .
_:restriction <https://example.org/value> "007"^^<http://www.w3.org/2001/XMLSchema#integer> .
_:restriction <https://example.org/other> <https://example.org/Cell> <https://example.org/graph> .
<https://example.org/Product> <http://www.w3.org/2000/01/rdf-schema#label> "Product"@en <https://example.org/graph> .
'''


class ExportTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix='ontology-web-test-')
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.repo = self.root / 'history'
        self.repo.mkdir()
        (self.repo / 'README.md').write_text('Isolated test history')
        export.git(self.repo, 'init', '-b', 'main')
        export.git(self.repo, 'config', 'user.name', 'Test Fixture')
        export.git(self.repo, 'config', 'user.email', 'fixture@example.invalid')
        export.git(self.repo, 'add', '.')
        export.git(self.repo, 'commit', '-m', 'Fixture')
        self.source = self.root / 'source.nq'
        self.source.write_text(FIXTURE)
        self.config = {'base_url': 'https://example.org/ontologies/',
                       'backend_url': 'http://127.0.0.1:1',
                       'graphs': ['default', 'https://example.org/graph'],
                       'history_repo': str(self.repo), 'publish_root': str(self.root / 'public')}

    def run_export(self):
        with redirect_stdout(io.StringIO()):
            return export.run(self.config, self.source)

    def assert_preserved(self, head, target):
        self.assertEqual(export.git(self.repo, 'rev-parse', 'HEAD'), head)
        self.assertEqual((self.root / 'public/current').resolve(), target)
        self.assertEqual(export.git(self.repo, 'status', '--porcelain').strip(), b'')

    def test_roundtrip_named_graphs_language_datatype_and_safe_html(self):
        result = self.run_export()
        self.assertEqual(result['quads'], 9)
        self.assertEqual(result['graphs'], 2)
        current = (self.root / 'public/current').resolve()
        manifest = export.validate_output(current, self.config['base_url'])
        self.assertEqual(manifest['quads'], 9)
        content = '\n'.join(p.read_text() for p in current.rglob('*.html'))
        self.assertIn('細胞', content)
        self.assertIn('&lt;script&gt;alert(1)&lt;/script&gt;', content)
        self.assertNotIn('<script>alert(1)</script>', content)
        self.assertNotIn('href="javascript:', content)
        self.assertNotIn('href="file:', content)
        nq = (current / 'data/dataset.nq').read_text()
        self.assertIn('"007"^^<http://www.w3.org/2001/XMLSchema#integer>', nq)
        self.assertIn('"細胞"@ja', nq)
        self.assertIn('<file:///data/biology/cell.ttl>', nq)
        self.assertIn('<https://example.org/graph> .', nq)
        self.assertFalse((current / 'scripts').exists())
        self.assertFalse((current / '.git').exists())

    def test_identical_reordered_renamed_blank_nodes_make_no_commit(self):
        first = self.run_export()
        self.source.write_text('\n'.join(reversed(FIXTURE.replace('_:restriction', '_:newLabel').splitlines())) + '\n')
        second = self.run_export()
        self.assertEqual(first['commit'], second['commit'])
        self.assertEqual(second['changed_files'], 0)
        self.assertFalse(second['new_commit'])

    def test_changed_subject_and_deleted_graph_remove_stale_files(self):
        first = self.run_export()
        old = json.loads((self.repo / 'content/manifest.json').read_text())
        self.source.write_text('\n'.join(line.replace('"細胞"@ja', '"細胞の改訂"@ja')
                                         for line in FIXTURE.splitlines()
                                         if not line.endswith('<https://example.org/graph> .')) + '\n')
        second = self.run_export()
        self.assertNotEqual(first['commit'], second['commit'])
        self.assertEqual(second['graphs'], 1)
        self.assertGreater(second['removed_files'], 0)
        deleted = next(g for g in old['graphs'] if g['name'] != 'default')
        self.assertFalse((self.repo / 'content' / deleted['page']).exists())
        self.assertIn('細胞の改訂', ''.join(p.read_text() for p in (self.repo / 'content/terms').glob('*.html')))

    def test_failures_preserve_previous_publication(self):
        self.run_export()
        head = export.git(self.repo, 'rev-parse', 'HEAD')
        target = (self.root / 'public/current').resolve()
        for invalid in ['', '<broken RDF']:
            self.source.write_text(invalid)
            with self.assertRaises((ValueError, SyntaxError)):
                self.run_export()
            self.assert_preserved(head, target)
        self.source.write_text(FIXTURE)
        for field in ('max_quads', 'max_output_bytes', 'max_response_bytes'):
            with self.subTest(field=field):
                self.config[field] = 1
                with self.assertRaises(ValueError):
                    self.run_export()
                self.config.pop(field)
                self.assert_preserved(head, target)
        with patch.object(export, 'canonicalize', side_effect=subprocess.TimeoutExpired('canonicalize', 1)):
            with self.assertRaises(subprocess.TimeoutExpired):
                self.run_export()
        self.assert_preserved(head, target)

    def test_dirty_worktree_is_not_overwritten(self):
        self.run_export()
        dirty = self.repo / 'notes.txt'
        dirty.write_text('preserve me')
        with self.assertRaises(ValueError):
            self.run_export()
        self.assertEqual(dirty.read_text(), 'preserve me')

    def test_scoped_queries_and_malformed_response_rejection(self):
        with self.assertRaises(ValueError):
            export.validate_config({**self.config, 'base_url': 'https://example.org/unsafe"path/'})
        query = export.query_for(['default', 'https://example.org/graph'])
        self.assertIn('VALUES ?g { <https://example.org/graph> }', query)
        self.assertNotIn('LIMIT', query)
        with self.assertRaises(ValueError):
            export.query_for(['https://example.org/g> } INSERT DATA {'])
        valid = {'variables': ['s', 'p', 'o', 'g'], 'results': [
            {'s': '<https://e/s>', 'p': '<https://e/p>', 'o': '"v"'}]}
        self.assertEqual(len(export.rows_to_quads(valid, self.config)), 1)
        for bad in [{'error': 'query failed'}, {'variables': ['s'], 'results': []},
                    {**valid, 'results': [{}]}, {**valid, 'results': valid['results'] * 2},
                    {**valid, 'results': [{**valid['results'][0], 'g': '<https://e/private>'}]}]:
            with self.assertRaises(ValueError):
                export.rows_to_quads(bad, self.config)

    def test_unselected_graph_is_not_exported(self):
        self.config['graphs'] = ['default']
        self.run_export()
        nq = (self.repo / 'content/data/dataset.nq').read_text()
        self.assertNotIn('<https://example.org/Product>', nq)
        self.assertNotIn('<https://example.org/graph>', nq)

    def test_broken_links_are_rejected_even_with_matching_file_hashes(self):
        self.run_export()
        content = self.repo / 'content'
        page = content / 'index.html'
        page.write_text(page.read_text() + '<a href="/ontologies/missing.html">broken</a>')
        manifest = json.loads((content / 'manifest.json').read_text())
        manifest['files']['index.html'] = export.sha(page.read_bytes())
        (content / 'manifest.json').write_bytes(export.json_bytes(manifest))
        with self.assertRaisesRegex(ValueError, 'Broken internal link'):
            export.validate_output(content, self.config['base_url'])

    def test_broken_namespace_anchor_is_rejected(self):
        self.run_export()
        content = self.repo / 'content'
        page = content / 'index.html'
        page.write_text(page.read_text() + '<a href="/ontologies/graphs/default.html#missing">broken</a>')
        manifest = json.loads((content / 'manifest.json').read_text())
        manifest['files']['index.html'] = export.sha(page.read_bytes())
        (content / 'manifest.json').write_bytes(export.json_bytes(manifest))
        with self.assertRaisesRegex(ValueError, 'Broken fragment link'):
            export.validate_output(content, self.config['base_url'])

    def test_existing_immutable_release_is_not_silently_replaced(self):
        result = self.run_export()
        current = (self.root / 'public/current').resolve()
        (current / 'index.html').write_text('tampered')
        with self.assertRaisesRegex(ValueError, 'hash mismatch'):
            export.publish(self.repo, self.root / 'public', self.config['base_url'])
        self.assertEqual((current / 'index.html').read_text(), 'tampered')
        self.assertEqual(export.git(self.repo, 'rev-parse', 'HEAD').decode().strip(), result['commit'])

    def test_concurrent_history_change_withholds_publication(self):
        result = self.run_export()
        previous = (self.root / 'public/current').resolve()
        with self.assertRaisesRegex(ValueError, 'changed concurrently'):
            export.publish(self.repo, self.root / 'public', self.config['base_url'], expected_commit='0' * 40)
        self.assertEqual((self.root / 'public/current').resolve(), previous)

    def test_http_errors_and_byte_limits_do_not_publish(self):
        self.run_export()
        head = export.git(self.repo, 'rev-parse', 'HEAD')
        target = (self.root / 'public/current').resolve()
        class Handler(BaseHTTPRequestHandler):
            def do_GET(self):
                self.send_response(200)
                self.end_headers()
                self.wfile.write(b'{"version":"test"}')
            def do_POST(self):
                self.send_response(200)
                self.end_headers()
                self.wfile.write(b'{"error":"query failed"}')
            def log_message(self, *args):
                pass
        server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            self.config['backend_url'] = f'http://127.0.0.1:{server.server_port}'
            with self.assertRaises(ValueError):
                export.run(self.config)
            with self.assertRaises(ValueError):
                export.fetch_json(self.config['backend_url'] + '/health', max_bytes=2)
            self.assert_preserved(head, target)
        finally:
            server.shutdown()
            server.server_close()
            worker.join()


if __name__ == '__main__':
    unittest.main()
