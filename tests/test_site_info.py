"""Observation boundaries: read-only calls, allowlists, stale data, partial catalogues.

Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
"""
import copy
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'scripts'))
import update_site_info as site

NOW = '2026-11-05T15:00:00+00:00'
LATER = '2026-11-05T15:05:00+00:00'
SECRET = '/private/runtime/credentials-never-public'


class FakeClient:
    def __init__(self):
        self.calls = []
        self.native = '2.1.0+local.abcdef123456'
        self.cap_native = self.native
        self.fail = False
        self.inconsistent = False
        self.contracts = False

    def health(self):
        if self.fail:
            raise ValueError(SECRET)
        health = {'ready': True, 'backend': {'ready': True}, 'tools': 2, 'private': SECRET}
        if self.contracts:
            health['profiles'] = {'/mcp/contracts': 2}
            health['tools'] = 3
        return health

    def rpc(self, path, method, params=None):
        self.calls.append((path, method, params))
        if method == 'server/discover':
            return {'supportedVersions': [site.PROTOCOL],
                    '_meta': {'io.modelcontextprotocol/serverInfo': {'version': '0.2.0+local.abcdef123456',
                                                                   'private': SECRET}}}
        assert method == 'tools/call' and params == {'name': 'onto_status', 'arguments': {}}
        return {'structuredContent': {'status': 'ok', 'version': self.native,
                                     'adapter_version': '0.2.0+local.123456abcdef',
                                     'triples_loaded': 42, 'private': SECRET,
                                     'capabilities': {'native_version': self.cap_native, 'checked_at': NOW,
                                                      'backend_image_id': 'sha256:' + 'a' * 64,
                                                      'optional_modes': {'clinical_crosswalk': {
                                                          'state': 'missing', 'path': SECRET}},
                                                      'private': SECRET}}}

    def catalogue(self, path):
        self.calls.append((path, 'tools/list', None))
        if path != '/mcp' and self.inconsistent:
            return {'not_in_full': True}
        if self.contracts and path == '/mcp/contracts':
            return {'onto_status': True, 'onto_contract_get': True}
        tools = {'onto_status': True, 'onto_version': False}
        if self.contracts and path == '/mcp':
            tools['onto_contract_get'] = True
        return tools


class SiteInfoTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.manifest = self.root / 'manifest.json'
        self.manifest.write_text(json.dumps({'quads': 40, 'subjects': 9, 'exported_at': NOW,
                                            'graphs': [{'name': 'default'}], 'dataset_sha256': 'b' * 64,
                                            'identity': {'source_version': '2.1.0+local.abcdef123456',
                                                         'generator': '0.1.0+local.abcdef123456'},
                                            'private': SECRET}))
        self.output = self.root / 'public/service.json'
        self.client = FakeClient()

    def publish(self, now=NOW):
        return site.publish(self.output, self.manifest, client=self.client, now=now)

    def test_native_server_without_adapter(self):
        original = self.client.rpc

        def native_rpc(*args):
            result = original(*args)
            result.get('structuredContent', {}).pop('adapter_version', None)
            return result

        self.client.rpc = native_rpc
        record = site.observe(self.client, None, NOW)
        self.assertIsNone(record['versions']['adapter'])
        self.assertEqual(record['check'], 'ok')

    def test_allowlists_readonly_calls_and_no_runtime_fields(self):
        result = self.publish()
        self.assertEqual(result['check'], 'ok')
        self.assertNotIn('image_id', result)
        self.assertEqual(result['metrics'], {'tools': 2, 'read_only': 1, 'triples_loaded': 42})
        self.assertEqual(result['profiles']['core']['endpoint'], '/mcp/core')
        self.assertEqual(result['export']['quads'], 40)
        self.assertNotIn(SECRET, self.output.read_text())
        self.assertNotIn('private', self.output.read_text())
        self.assertNotIn('inputSchema', self.output.read_text())
        self.assertEqual(self.output.stat().st_mode & 0o777, 0o644)
        self.assertEqual([p for _, m, p in self.client.calls if m == 'tools/call'],
                         [{'name': 'onto_status', 'arguments': {}}])

    def test_publishes_contract_profile_when_discovered(self):
        self.client.contracts = True
        result = self.publish()
        self.assertEqual(result['check'], 'ok')
        self.assertEqual(result['profiles']['contracts']['names'], ['onto_contract_get', 'onto_status'])
        self.assertIn(('/mcp/contracts', 'tools/list', None), self.client.calls)

    def test_failed_check_preserves_last_success_and_marks_unknown(self):
        first = self.publish()
        self.client.fail = True
        failed = self.publish(LATER)
        self.assertEqual(failed['check'], 'failed')
        self.assertEqual(failed['last_success_at'], NOW)
        self.assertEqual(failed['checked_at'], LATER)
        self.assertEqual(failed['metrics'], first['metrics'])
        self.assertNotIn(SECRET, self.output.read_text())

    def test_first_failed_check_and_corrupt_old_record_are_not_success(self):
        self.client.fail = True
        failed = self.publish()
        self.assertIsNone(failed['last_success_at'])
        self.assertNotIn('tools', failed)
        self.output.write_text('invalid previous JSON')
        self.assertEqual(self.publish(LATER)['check'], 'failed')

    def test_mismatched_native_inventory_is_not_advertised_as_current(self):
        self.client.cap_native = '2.1.0+local.111111111111'
        result = self.publish()
        self.assertEqual(result['check'], 'ok')
        self.assertNotIn('image_id', result)
        self.assertIsNone(result['optional']['checked_at'])
        self.assertTrue(all(v == 'unknown' for v in result['optional']['modes'].values()))

    def test_partial_catalogue_does_not_replace_last_valid_catalogue(self):
        original = self.publish()
        self.client.inconsistent = True
        failed = self.publish(LATER)
        self.assertEqual(failed['check'], 'failed')
        self.assertEqual(failed['tools'], original['tools'])

    def test_bad_digest_or_unbounded_export_does_not_claim_success(self):
        data = json.loads(self.manifest.read_text())
        for key, value in [('dataset_sha256', SECRET), ('quads', True)]:
            changed = copy.deepcopy(data)
            changed[key] = value
            self.manifest.write_text(json.dumps(changed))
            self.assertEqual(self.publish()['check'], 'failed')

    def test_loopback_only_and_no_writing_tool_calls(self):
        for url in ['https://example.org', 'http://127.0.0.1:80/api',
                    'http://user:pass@127.0.0.1:80', 'http://127.0.0.1:80?secret=abc']:
            with self.assertRaises(ValueError):
                site.Client(url)
        client = site.Client('http://127.0.0.1:8081')
        for path, method, params in [('/mcp', 'tools/call', {'name': 'onto_clear', 'arguments': {}}),
                                      ('/api/query', 'tools/list', {}),
                                      ('/mcp', 'notifications/initialized', {})]:
            with self.assertRaises(ValueError):
                client.rpc(path, method, params)

    def test_catalogue_pagination_repetition_and_duplicate_fail(self):
        client = site.Client('http://127.0.0.1:8081')
        page = {'tools': [{'name': 'onto_status', 'annotations': {'readOnlyHint': True}}], 'nextCursor': 'again'}
        with patch.object(client, 'rpc', return_value=page), self.assertRaises(ValueError):
            client.catalogue('/mcp')
        with patch.object(client, 'rpc', return_value={'tools': [], 'nextCursor': 'again'}), self.assertRaises(ValueError):
            client.catalogue('/mcp')
        with patch.object(client, 'rpc', return_value={'tools': [{'name': SECRET}]}), self.assertRaises(ValueError):
            client.catalogue('/mcp')

    def test_http_contract_has_required_accept_and_only_readonly_status(self):
        client = site.Client('http://127.0.0.1:8081')
        calls = []

        def respond(request, timeout):
            calls.append(request)
            body = json.loads(request.data)
            self.assertEqual(request.get_header('Accept'), 'application/json, text/event-stream')
            self.assertEqual(timeout, 8)
            self.assertEqual(body['method'], 'tools/call')
            self.assertEqual(body['params']['name'], 'onto_status')
            self.assertEqual(body['params']['arguments'], {})
            return io.BytesIO(json.dumps({'id': body['id'], 'result': {'resultType': 'complete'}}).encode())

        with patch.object(client.opener, 'open', side_effect=respond):
            client.rpc('/mcp', 'tools/call', {'name': 'onto_status', 'arguments': {}})
        self.assertEqual(len(calls), 1)
        with self.assertRaises(ValueError):
            site.NoRedirect().redirect_request(None, None, 302, '', {}, 'https://example.org/private')


if __name__ == '__main__':
    unittest.main()
