#!/usr/bin/env python3
"""Live read-only browsing and temporary calculation acceptance.

Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
"""
import argparse
import json
import re
from pathlib import Path
from urllib.parse import urlsplit
from playwright.sync_api import expect, sync_playwright


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--url', required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--browser', type=Path)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    origin = args.url.rstrip('/')
    errors, requests, submissions = [], [], []
    with sync_playwright() as p:
        browser = p.chromium.launch(headless=True, executable_path=str(args.browser) if args.browser else None)
        context = browser.new_context(viewport={'width': 1400, 'height': 1000}, accept_downloads=True)
        page = context.new_page()
        page.on('pageerror', lambda error: errors.append(str(error)))

        def observe(req):
            requests.append((req.method, urlsplit(req.url).path))
            if req.method == 'POST' and req.url.endswith('/web-api/v1/calculate'):
                submissions.append(req.post_data_json)
        context.on('request', observe)
        assert page.goto(origin + '/explore/', wait_until='networkidle').status == 200
        expect(page.locator('#live-status')).to_contain_text('現在の公開グラフ', timeout=15000)
        expect(page.locator('#resource-list li').first).to_be_visible(timeout=15000)
        assert page.locator('#resource-list li').count() <= 25
        assert not page.locator('#auto-refresh').is_checked()
        page.locator('#resource-list a').first.click()
        expect(page.locator('#resource-time')).to_contain_text('JST', timeout=15000)
        expect(page.locator('#resource-properties dt').first).to_be_visible()
        assert '?id=' in page.url or '&id=' in page.url
        page.screenshot(path=args.output / 'desktop-explore.png', full_page=True)
        page.locator('#browse-next').click()
        expect(page.locator('#browse-page')).to_contain_text('26', timeout=15000)
        page.locator('#browse-query').fill('<script>alert(1)</script>')
        page.locator('#browse-query').press('Enter')
        expect(page.locator('#browse-message')).to_contain_text('該当なし', timeout=15000)
        assert page.locator('#resource-list script').count() == 0
        assert len(submissions) == 0

        page.goto(origin + '/workbench/', wait_until='networkidle')
        page.locator('#load-example').click()
        assert 'Fido' in page.locator('#rdf-input').input_value()
        assert not submissions  # loading the example does not send data
        page.locator('#run-job').click()
        expect(page.locator('#job-result')).to_be_visible(timeout=20000)
        expect(page.locator('#rdf-output')).to_have_value(re.compile('.*<https://example.org/Fido>.*<https://example.org/Animal>.*', re.S))
        expect(page.locator('#job-scope')).to_contain_text('共有データの変更なし')
        with page.expect_download() as info:
            page.locator('#download-result').click()
        download = info.value
        assert download.suggested_filename == 'ontology-result.nt'
        target = args.output / download.suggested_filename
        download.save_as(target)
        assert '<https://example.org/Animal>' in target.read_text()
        page.screenshot(path=args.output / 'desktop-workbench.png', full_page=True)
        # Local file names/paths never become server path arguments.
        page.locator('#input-file').set_input_files({'name': 'local-example.nt', 'mimeType': 'application/n-triples', 'buffer': b'<urn:test> <urn:label> "hello" .\n'})
        expect(page.locator('#job-message')).to_contain_text('ブラウザで開きました')
        assert len(submissions) == 1
        expect(page.locator('#input-format')).to_have_value('ntriples')
        page.locator('#operation').select_option('convert')
        page.locator('#output-format').select_option('jsonld')
        page.locator('#run-job').click()
        expect(page.locator('#job-result')).to_be_visible(timeout=20000)
        assert json.loads(page.locator('#rdf-output').input_value())
        assert all('path' not in item and 'url' not in item for item in submissions)
        page.locator('#rdf-input').fill('this is not Turtle')
        page.locator('#input-format').select_option('turtle')
        page.locator('#operation').select_option('validate')
        page.locator('#run-job').click()
        expect(page.locator('#job-message')).to_contain_text('失敗', timeout=20000)
        expect(page.locator('#job-result')).to_be_hidden()
        assert '/run/' not in page.locator('#job-message').inner_text()
        page.locator('#load-example').click()
        page.locator('#run-job').click()
        expect(page.locator('#job-summary')).to_contain_text('構文検証に合格', timeout=20000)

        # A stalled transport is intercepted in the browser only. Cancel must
        # clear the pending UI without publishing an old or partial success.
        held = []
        page.route('**/web-api/v1/calculate', lambda route: held.append(route))
        page.locator('#run-job').click()
        expect(page.locator('#cancel-job')).to_be_visible()
        page.locator('#cancel-job').click()
        expect(page.locator('#job-message')).to_contain_text('中止しました')
        expect(page.locator('#job-result')).to_be_hidden()
        for route in held:
            route.abort()
        page.unroute('**/web-api/v1/calculate')

        for width in [360,390,768]:
            page.set_viewport_size({'width':width,'height':844})
            for path in ['/workbench/', '/explore/']:
                page.goto(origin + path, wait_until='networkidle')
                assert page.evaluate('document.documentElement.scrollWidth <= innerWidth'), (path,width)
                assert page.locator('header nav a[aria-current="page"]').get_attribute('href') == path
                if width == 390:
                    page.screenshot(path=args.output / ('mobile-' + path.strip('/') + '.png'),full_page=True)

        # Fault responses do not retain a stale list presented as current.
        page.route('**/web-api/v1/status*', lambda route: route.fulfill(status=503,json={'error':{'message':'テスト用の取得失敗'}}))
        page.locator('#live-refresh').click()
        expect(page.locator('#live-status')).to_contain_text('最新の取得に失敗')
        expect(page.locator('#resource-list li')).to_have_count(0)
        page.unroute('**/web-api/v1/status*')
        page.evaluate('navigator.serviceWorker.ready.then(() => true)')
        cache_urls=page.evaluate('''async () => {
          const paths=[];
          for(const name of await caches.keys()) for(const req of await (await caches.open(name)).keys()) paths.push(new URL(req.url).pathname);
          return paths;
        }''')
        assert not any(path.startswith(('/web-api/','/mcp','/api','/health')) for path in cache_urls)
        context.set_offline(True)
        page.goto(origin + '/explore/',wait_until='load')
        expect(page.locator('#live-status')).to_contain_text('最新の取得に失敗',timeout=10000)
        page.goto(origin + '/workbench/',wait_until='load')
        page.locator('#load-example').click()
        page.locator('#run-job').click()
        expect(page.locator('#job-message')).to_contain_text('ネットワークに接続できません')
        context.set_offline(False)
        assert not any(path.startswith(('/mcp','/api','/health')) for _,path in requests)
        assert not errors,errors
        result={'browser':browser.version,'live_search_detail_pagination':'passed','private_inference_conversion_download':'passed',
                'invalid_input_cancel_and_failure':'passed','local_file_requires_submit':'passed','mobile_widths':[360,390,768],
                'api_results_cached':False,'offline':'passed','page_errors':errors}
        browser.close()
    (args.output/'live-browser.json').write_text(json.dumps(result,ensure_ascii=False,indent=2)+'\n')
    print(json.dumps(result,ensure_ascii=False,indent=2))


if __name__=='__main__':
    main()
