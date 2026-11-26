#!/usr/bin/env python3
"""Verify public contract navigation against a live, disposable contract fixture.

Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
"""
import argparse
import json
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--url', required=True)
    parser.add_argument('--browser', type=Path)
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    origin = args.url.rstrip('/')
    errors = []
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(
            headless=True, executable_path=str(args.browser) if args.browser else None)
        context = browser.new_context(viewport={'width': 1280, 'height': 900})
        page = context.new_page()
        page.on('pageerror', lambda error: errors.append(str(error)))
        assert page.goto(origin, wait_until='networkidle').ok
        page.get_by_role('link', name='データ契約', exact=True).click()
        listing = page.locator('#contract-list')
        draft = listing.get_by_role('link', name='実行記録の下書き')
        release = listing.get_by_role('link', name='実行記録', exact=True)
        expect(draft).to_be_visible()
        expect(release).to_be_visible()
        state = page.get_by_label('状態')
        state.select_option('released')
        expect(draft).to_have_count(0)
        expect(release).to_be_visible()
        page.get_by_label('契約の名前・定義・IRI').fill('見つからない契約')
        page.get_by_role('button', name='検索', exact=True).click()
        expect(page.get_by_role('status')).to_have_text('条件に該当する契約はありません。')
        page.get_by_label('契約の名前・定義・IRI').fill('実行')
        state.select_option('draft')
        expect(draft).to_be_visible()
        draft.click()
        expect(page.get_by_role('heading', name='実行記録の下書き', exact=True)).to_be_visible()
        expect(page.locator('#contract-edition')).to_have_text('下書き')
        assert urlsplit(page.url).path == '/contracts/run/draft'
        # The shape returned for the draft is distinct from the release.
        draft_shapes = page.get_by_role('link', name='SHACL 制約（Turtle）').get_attribute('href')
        shape_response = page.request.get(origin + draft_shapes)
        assert shape_response.ok and 'minCount' in shape_response.text()
        assert shape_response.headers['content-type'].startswith('text/turtle')
        assert shape_response.headers['cache-control'] == 'no-store'
        page.screenshot(path=args.output / 'draft.png', full_page=True)
        assert page.goto(origin + '/contracts/run/1.0', wait_until='networkidle').ok
        expect(page.locator('#contract-edition')).to_have_text('確定版 1.0')
        released_shapes = page.get_by_role('link', name='SHACL 制約（Turtle）').get_attribute('href')
        assert 'minCount' not in page.request.get(origin + released_shapes).text()
        fixture = page.get_by_role('link', name='サンプル missing-start').get_attribute('href')
        assert 'urn:example:run' in page.request.get(origin + fixture).text()
        assert page.goto(origin + '/vocab/run#Run', wait_until='networkidle').ok
        expect(page.locator('#Run')).to_contain_text('実行')
        expect(page.locator('#contract-edition')).to_have_text('確定版 1.0')
        direct = page.request.get(origin + '/vocab/run', headers={'Accept': 'text/turtle'})
        assert direct.ok and direct.headers['content-type'].startswith('text/turtle')
        assert direct.headers['vary'] == 'Accept'
        assert '/vocab/run#Run>' in direct.text()
        assert not page.request.post(origin + '/web-api/v1/contracts', data={}).ok
        for width in (360, 390, 768):
            page.set_viewport_size({'width': width, 'height': 844})
            for path in ('/contracts/', '/contracts/run/draft', '/vocab/run#Run'):
                assert page.goto(origin + path, wait_until='networkidle').ok
                expect(page.locator('#contract-status')).to_have_text('')
                assert page.evaluate('document.documentElement.scrollWidth <= innerWidth'), (width, path)
                if width == 390:
                    page.screenshot(path=args.output / ('mobile-' + path.strip('/').replace('/', '-') + '.png'),
                                    full_page=True)
        cache_paths = page.evaluate("""async () => {
          await navigator.serviceWorker.ready;
          return (await Promise.all((await caches.keys()).map(async (name) =>
            (await (await caches.open(name)).keys()).map(request => new URL(request.url).pathname)))).flat();
        }""")
        assert '/contracts/' in cache_paths
        assert not any(p.startswith(('/web-api/', '/vocab/', '/contracts/run/')) for p in cache_paths)
        assert not errors, errors
        report = {'browser': browser.version, 'search_and_status_filter': 'passed', 'draft_and_release': 'passed',
                  'term_permalink_and_turtle': 'passed', 'public_write_denied': True,
                  'responsive_widths': [360, 390, 768], 'contract_rdf_cached': False, 'page_errors': errors}
        browser.close()
    (args.output / 'contracts-browser.json').write_text(json.dumps(report, ensure_ascii=False, indent=2) + '\n')
    print(json.dumps(report, ensure_ascii=False))


if __name__ == '__main__':
    main()
