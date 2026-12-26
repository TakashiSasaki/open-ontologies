#!/usr/bin/env python3
"""Publish an allowlisted, read-only MCP observation; never publish raw responses.

Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
"""
import argparse
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import re
import tempfile
from urllib.parse import urlsplit
import urllib.request

PROTOCOL = '2026-07-28'
PROFILES = ('core', 'authoring', 'validation', 'reasoning', 'data')
OPTIONAL_PROFILES = ('contracts',)
MODES = ('classical_planning', 'clinical_crosswalk', 'external_fol', 'external_smt',
         'proof_certification', 'semantic_search', 'verified_shacl')
VERSION = re.compile(r'[A-Za-z0-9][A-Za-z0-9.+_-]{0,99}\Z')
NAME = re.compile(r'[a-z][a-z0-9_]{0,99}\Z')
SHA = re.compile(r'[0-9a-f]{64}\Z')


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise ValueError('Observation redirects are not allowed')


def stamp(value):
    if not isinstance(value, str) or len(value) > 40:
        raise ValueError('Invalid timestamp')
    parsed = datetime.fromisoformat(value.replace('Z', '+00:00'))
    if parsed.tzinfo is None:
        raise ValueError('Timestamp has no timezone')
    return parsed.astimezone(timezone.utc).isoformat(timespec='seconds')


def version(value):
    if not isinstance(value, str) or not VERSION.fullmatch(value):
        raise ValueError('Invalid version')
    return value


def count(value):
    if type(value) is not int or value < 0 or value > 10**12:
        raise ValueError('Invalid count')
    return value


class Client:
    def __init__(self, base):
        parsed = urlsplit(base)
        if (parsed.scheme != 'http' or parsed.hostname != '127.0.0.1' or not parsed.port
                or parsed.path not in ('', '/') or parsed.query or parsed.fragment or parsed.username):
            raise ValueError('Only an explicit loopback HTTP origin is allowed')
        self.base, self.sequence = base.rstrip('/'), 0
        # Local probes must not be routed through HTTP_PROXY.
        self.opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())

    def request(self, path, body=None, headers=None):
        req = urllib.request.Request(self.base + path, data=body, headers=headers or {})
        with self.opener.open(req, timeout=8) as response:
            raw = response.read(8 * 1024 * 1024 + 1)
        if len(raw) > 8 * 1024 * 1024:
            raise ValueError('Response exceeds observation limit')
        value = json.loads(raw)
        if not isinstance(value, dict):
            raise ValueError('Expected object')
        return value

    def health(self):
        return self.request('/healthz')

    def rpc(self, path, method, params=None):
        if path not in ('/mcp', *('/mcp/' + p for p in PROFILES + OPTIONAL_PROFILES)):
            raise ValueError('Unexpected MCP path')
        if method not in ('server/discover', 'tools/list', 'tools/call'):
            raise ValueError('Only discovery and read-only status are allowed')
        params = dict(params or {})
        if method == 'tools/call' and params != {'name': 'onto_status', 'arguments': {}}:
            raise ValueError('Only onto_status may be called')
        params['_meta'] = {'io.modelcontextprotocol/protocolVersion': PROTOCOL,
                           'io.modelcontextprotocol/clientInfo': {'name': 'public-site-observer', 'version': '1.0'},
                           'io.modelcontextprotocol/clientCapabilities': {}}
        self.sequence += 1
        headers = {'Content-Type': 'application/json', 'Accept': 'application/json, text/event-stream',
                   'MCP-Protocol-Version': PROTOCOL, 'Mcp-Method': method}
        if 'name' in params:
            headers['Mcp-Name'] = params['name']
        reply = self.request(path, json.dumps({'jsonrpc': '2.0', 'id': self.sequence,
                                              'method': method, 'params': params}).encode(), headers)
        if reply.get('id') != self.sequence or 'error' in reply:
            raise ValueError('MCP observation failed')
        result = reply['result']
        if result.get('resultType') != 'complete' or result.get('isError'):
            raise ValueError('Incomplete/error MCP response')
        return result

    def catalogue(self, path):
        tools, seen, cursor = {}, set(), None
        for _ in range(10):
            page = self.rpc(path, 'tools/list', {'cursor': cursor} if cursor else {})
            for tool in page['tools']:
                name = tool['name']
                if not NAME.fullmatch(name) or name in tools or len(tools) >= 500:
                    raise ValueError('Invalid/duplicate tool name or too many tools')
                tools[name] = tool.get('annotations', {}).get('readOnlyHint') is True
            cursor = page.get('nextCursor')
            if not cursor:
                return tools
            if not isinstance(cursor, str) or len(cursor) > 2048 or cursor in seen:
                raise ValueError('Invalid pagination')
            seen.add(cursor)
        raise ValueError('Incomplete catalogue')


def status_payload(result):
    # Prefer the actual structured result; text is a compatibility fallback.
    value = result.get('structuredContent')
    if not isinstance(value, dict) or 'version' not in value:
        values = [json.loads(c['text']) for c in result.get('content', []) if c.get('type') == 'text']
        value = next(v for v in values if isinstance(v, dict) and 'version' in v)
    if value.get('status') != 'ok' or value.get('error'):
        raise ValueError('Core status did not succeed')
    return value


def export_info(path):
    with Path(path).open('rb') as stream:
        raw = stream.read(16 * 1024 * 1024 + 1)
    if len(raw) > 16 * 1024 * 1024:
        raise ValueError('Export manifest exceeds limit')
    obj = json.loads(raw)
    digest = obj['dataset_sha256']
    if not isinstance(digest, str) or not SHA.fullmatch(digest):
        raise ValueError('Invalid dataset digest')
    return {'exported_at': stamp(obj['exported_at']), 'quads': count(obj['quads']),
            'subjects': count(obj['subjects']), 'graphs': len(obj['graphs']), 'dataset_sha256': digest,
            'native_version': version(obj['identity']['source_version']),
            'generator': version(obj['identity']['generator'])}


def observe(client, manifest, now):
    health = client.health()
    if health.get('ready') is not True or health.get('backend', {}).get('ready') is not True:
        raise ValueError('Core not ready')
    discover = client.rpc('/mcp', 'server/discover')
    status = status_payload(client.rpc('/mcp', 'tools/call', {'name': 'onto_status', 'arguments': {}}))
    tools = client.catalogue('/mcp')
    if not tools or count(health['tools']) != len(tools):
        raise ValueError('Catalogue count disagrees with health')
    profiles = {'full': {'endpoint': '/mcp', 'tools': len(tools), 'names': sorted(tools)}}
    active_optional = tuple(p for p in OPTIONAL_PROFILES if '/mcp/' + p in health.get('profiles', {}))
    for profile in PROFILES + active_optional:
        members = client.catalogue('/mcp/' + profile)
        if not members or any(name not in tools or tools[name] != hint for name, hint in members.items()):
            raise ValueError('Profile is not a consistent subset')
        profiles[profile] = {'endpoint': '/mcp/' + profile, 'tools': len(members), 'names': sorted(members)}
    native = version(status['version'])
    caps = status.get('capabilities', {})
    inventory_matches = caps.get('native_version') == native
    optional = {'checked_at': stamp(caps['checked_at']) if inventory_matches else None, 'modes': {}}
    for mode in MODES:
        state = caps.get('optional_modes', {}).get(mode, {}).get('state') if inventory_matches else None
        optional['modes'][mode] = state if state in ('missing', 'available') else 'unknown'
    protocols = discover['supportedVersions']
    if not isinstance(protocols, list) or len(protocols) > 20 or any(
            not isinstance(v, str) or not re.fullmatch(r'\d{4}-\d{2}-\d{2}', v) for v in protocols):
        raise ValueError('Invalid protocol versions')
    result = {'schema_version': 1, 'check': 'ok', 'checked_at': now, 'last_success_at': now,
              'versions': {'native': native, 'adapter': version(status['adapter_version']) if 'adapter_version' in status else None,
                           'bridge': version(discover['_meta']['io.modelcontextprotocol/serverInfo']['version'])},
              'protocols': protocols, 'tools': [{'name': n, 'read_only': tools[n]} for n in sorted(tools)],
              'profiles': profiles, 'metrics': {'tools': len(tools), 'read_only': sum(tools.values()),
                                             'triples_loaded': count(status['triples_loaded'])},
              'optional': optional}
    if manifest is not None:
        result['export'] = export_info(manifest)
    image = caps.get('backend_image_id', '')
    if inventory_matches and isinstance(image, str) and re.fullmatch(r'sha256:[0-9a-f]{64}', image):
        result['image_id'] = image
    return result


def publish(output, manifest, base='http://127.0.0.1:18081', client=None, now=None):
    now = stamp(now or datetime.now(timezone.utc).isoformat())
    output = Path(output)
    # Never merge raw runtime fields into an older public observation.
    try:
        result = observe(client or Client(base), manifest, now)
    except Exception:
        result = {'schema_version': 1, 'check': 'failed', 'checked_at': now, 'last_success_at': None}
        # Earlier records are already allowlisted by this script; keep the last
        # successful observation visibly stale, never report it as a new success.
        if output.is_file():
            try:
                old = json.loads(output.read_bytes())
                if old.get('schema_version') == 1 and old.get('last_success_at'):
                    result = {**old, 'check': 'failed', 'checked_at': now}
            except (ValueError, AttributeError):
                pass
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=output.parent, prefix='.service-', delete=False) as stream:
        temporary = Path(stream.name)
        try:
            stream.write((json.dumps(result, ensure_ascii=False, indent=2) + '\n').encode())
            stream.flush()
            os.fsync(stream.fileno())
            os.chmod(temporary, 0o644)
            os.replace(temporary, output)
        finally:
            temporary.unlink(missing_ok=True)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--manifest', type=Path, help='Optional provenance for a separately managed RDF export')
    parser.add_argument('--backend', default='http://127.0.0.1:18081')
    args = parser.parse_args()
    result = publish(args.output, args.manifest, args.backend)
    print(json.dumps({'check': result['check'], 'checked_at': result['checked_at']}))
    return 0 if result['check'] == 'ok' else 1


if __name__ == '__main__':
    raise SystemExit(main())
