#!/usr/bin/env python3
"""Read-only browser acceptance for the deployed export and existing PWA.

Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
"""
import argparse
import hashlib
import json
from pathlib import Path
from urllib.parse import urlsplit
from playwright.sync_api import expect, sync_playwright


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--url', required=True)
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('--browser', type=Path)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    base = args.url.rstrip('/') + '/'
    origin = '{0.scheme}://{0.netloc}'.format(urlsplit(base))
    errors, requests = [], []
    expected_offline = {'active': False}
    results = {}
    with sync_playwright() as p:
        browser = p.chromium.launch(headless=True,
                                    executable_path=str(args.browser) if args.browser else None)
        results['browser'] = browser.version
        context = browser.new_context(viewport={'width': 1365, 'height': 950},
                                      permissions=['clipboard-read', 'clipboard-write'])
        context.on('request', lambda request: requests.append(request.url))
        page = context.new_page()
        page.on('pageerror', lambda error: errors.append(str(error)))
        page.on('console', lambda message: errors.append(message.text)
                if message.type == 'error' and not expected_offline['active'] else None)
        assert page.goto(base, wait_until='networkidle').status == 200
        manifest_response = page.request.get(base + 'manifest.json')
        assert manifest_response.ok
        manifest = manifest_response.json()
        results['quads'], results['subjects'] = manifest['quads'], manifest['subjects']
        assert str(manifest['quads']) in page.locator('main').inner_text()
        page.screenshot(path=args.output / 'desktop-index.png', full_page=True)
        for relative in ['data/dataset.nq', 'sitemap.xml']:
            response = page.request.get(base + relative)
            assert response.ok
            assert hashlib.sha256(response.body()).hexdigest() == manifest['files'][relative]
        graph = manifest['graphs'][0]['page']
        page.goto(base + graph, wait_until='networkidle')
        assert page.locator('[data-search]').count() > 0
        assert page.locator('details.namespace[open]').count() == 0
        label = page.locator('[data-search]:visible a').first.inner_text()
        page.locator('[data-filter]').fill(label)
        assert page.locator('[data-search]:visible').count() > 0
        page.locator('[data-filter]').fill('no-match-7b54a96a')
        assert page.locator('[data-search]:visible').count() == 0
        page.locator('[data-filter]').fill('')
        page.screenshot(path=args.output / 'desktop-graph.png')
        target = page.locator('[data-search]:visible a').first
        title = target.inner_text()
        target.click()
        page.wait_for_load_state('networkidle')
        assert page.locator('h1').inner_text() == title
        assert page.locator('tbody tr').count() > 0
        page.screenshot(path=args.output / 'desktop-term.png', full_page=True)
        for path, name in [(base, 'mobile-index'), (base + graph, 'mobile-graph'), (page.url, 'mobile-term')]:
            page.set_viewport_size({'width': 390, 'height': 844})
            page.goto(path, wait_until='networkidle')
            assert page.evaluate('document.documentElement.scrollWidth <= innerWidth'), name
            page.screenshot(path=args.output / (name + '.png'))
        # The existing root PWA must remain functional and must never cache
        # ontology snapshots or MCP/API requests.
        page.goto(origin + '/', wait_until='networkidle')
        await_ready = 'navigator.serviceWorker.ready.then(() => true)'
        assert page.evaluate(await_ready)
        page.evaluate('''() => new Promise(resolve => {
          if (navigator.serviceWorker.controller) resolve(true);
          else navigator.serviceWorker.addEventListener('controllerchange', () => resolve(true), {once:true});
        })''')
        page.locator('#copy').click()
        expect(page.locator('#copy-status')).not_to_have_text('')
        assert page.evaluate('navigator.clipboard.readText()') == 'https://open-ontologies.moukaeritai.work/mcp/core'
        page.evaluate('installPrompt = null')
        page.locator('#install').click()
        assert page.locator('#install-help').is_visible()
        page.locator('#close-help').click()
        cache_urls = page.evaluate('''async () => {
          const urls = [];
          for (const name of await caches.keys()) {
            for (const request of await (await caches.open(name)).keys()) urls.push(request.url);
          }
          return urls;
        }''')
        assert not any('/ontologies/' in url or '/mcp' in url or '/api/' in url or '/service.json' in url
                       for url in cache_urls)
        expected_offline['active'] = True
        context.set_offline(True)
        page.reload(wait_until='load')
        assert page.locator('h1').is_visible()
        assert page.locator('a[href="/ontologies/"]').count() >= 1
        context.set_offline(False)
        assert not any('/api/' in url or urlsplit(url).path.startswith('/mcp') for url in requests)
        assert not errors, errors
        results.update({'search': 'passed', 'term_navigation': 'passed', 'mobile_overflow': False,
                        'public_download_hashes': 'matched', 'pwa_offline': 'passed',
                        'clipboard': 'passed', 'installation_help': 'passed',
                        'export_cached_by_pwa': False, 'live_api_called_by_page': False,
                        'console_errors': errors})
        browser.close()
    (args.output / 'browser.json').write_text(json.dumps(results, ensure_ascii=False, indent=2) + '\n')
    print(json.dumps(results, ensure_ascii=False, indent=2))


if __name__ == '__main__':
    main()
