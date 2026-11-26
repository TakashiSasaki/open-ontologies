#!/usr/bin/env python3
"""Live read-only browsing and temporary calculation acceptance.

Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
"""
import argparse
import json
import re
from pathlib import Path
from urllib.parse import parse_qs, urlsplit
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
        page.clock.install()
        assert page.goto(origin + '/', wait_until='networkidle').status == 200
        expect(page.locator('#catalog-status')).to_contain_text('ライブ')
        expect(page.locator('#catalog-time')).to_contain_text('JST')
        assert int(page.locator('#catalog-triples').inner_text().replace(',', '')) > 0
        expect(page.locator('#vocabulary-rows tr').first).to_be_visible()
        expect(page.locator('#ontology-list li').first).to_be_visible()
        page.screenshot(path=args.output / 'desktop-catalog.png', full_page=True)

        vocabularies = page.locator('#vocabulary-rows')
        page.locator('#vocabulary-filter').fill('Friend of a Friend')
        foaf = vocabularies.get_by_role('link', name='Friend of a Friend (FOAF) vocabulary', exact=True)
        expect(foaf).to_be_visible()
        foaf.click()
        expect(page.locator('#browse-scope-name')).to_have_text('Friend of a Friend (FOAF) vocabulary', timeout=15000)
        page.goto(origin + '/', wait_until='networkidle')
        wot_namespace = 'http://xmlns.com/wot/0.1/'
        inventory = page.request.get(origin + '/web-api/v1/inventory').json()
        wot_group = next(group for group in inventory['vocabularies'] if group['namespace'] == wot_namespace)
        wot_title = wot_group.get('label') or 'wot 0.1'
        page.locator('#vocabulary-filter').fill(wot_title)
        wot = vocabularies.get_by_role('link', name=wot_title, exact=True)
        expect(wot).to_be_visible()
        assert parse_qs(urlsplit(wot.get_attribute('href')).query)['namespace'] == [wot_namespace]
        wot.click()
        expect(page.locator('#browse-scope-name')).to_have_text(wot_title, timeout=15000)
        page.goto(origin + '/', wait_until='networkidle')

        page.locator('#vocabulary-filter').fill('ダブリンコア')
        dublin_core = page.locator('#vocabulary-rows').get_by_role('link', name='Dublin Core Elements 1.1', exact=True)
        dcmi_terms = page.locator('#vocabulary-rows').get_by_role('link', name='DCMI Metadata Terms', exact=True)
        expect(dublin_core).to_be_visible()
        expect(dcmi_terms).to_be_visible()
        assert parse_qs(urlsplit(dcmi_terms.get_attribute('href')).query)['namespace'] == ['http://purl.org/dc/terms/']
        dublin_core.click()
        assert parse_qs(urlsplit(page.url).query)['namespace'] == ['http://purl.org/dc/elements/1.1/']
        expect(page.locator('#browse-scope-name')).to_have_text('Dublin Core Elements 1.1')
        expect(page.locator('#resource-list li').first).to_be_visible(timeout=15000)
        page.goto(origin + '/', wait_until='networkidle')
        page.locator('#vocabulary-filter').fill('FIBO')
        expect(page.locator('#vocabulary-rows tr')).to_have_count(1)
        group = page.locator('#vocabulary-rows tr').first
        expect(group).to_contain_text('FIBO')
        group.get_by_role('link', name=re.compile('のクラス')).click()
        group_url = page.url
        params = parse_qs(urlsplit(group_url).query)
        assert params['kind'] == ['class'] and params['namespace'] == ['https://spec.edmcouncil.org/fibo/ontology/']
        expect(page.locator('#browse-namespace')).to_contain_text('https://spec.edmcouncil.org/fibo/ontology/')
        expect(page.locator('#resource-list li').first).to_be_visible(timeout=15000)
        assert all(value.startswith(params['namespace'][0]) for value in page.locator('#resource-list li code').all_text_contents())
        page.locator('#resource-list a').first.click()
        expect(page.locator('#resource-time')).to_contain_text('JST')
        permalink = page.locator('#resource-permalink').evaluate('el => el.href')
        resource_id = parse_qs(urlsplit(permalink).query)['id'][0]
        with browser.new_context() as recipient:
            shared = recipient.new_page()
            assert shared.goto(permalink, wait_until='networkidle').status == 200
            expect(shared.locator('#resource-title')).to_have_text(resource_id)
            expect(shared.locator('#resource-properties dt').first).to_be_visible()
            shared.goto(group_url, wait_until='networkidle')
            expect(shared.locator('#browse-namespace')).to_be_visible()
            expect(shared.locator('#browse-kind')).to_have_value('class')

        # A new search explicitly keeps the vocabulary scope but clears the
        # preceding resource detail. An empty scoped result can be retried
        # across the graph with the same term and resource type.
        expect(page.locator('#browse-scope-name')).to_have_text('FIBO')
        expect(page.locator('#browse-submit')).to_have_text('範囲内を検索')
        page.locator('#browse-kind').select_option('all')
        page.locator('#browse-query').fill('foaf')
        page.locator('#browse-query').press('Enter')
        expect(page.locator('#browse-message')).to_contain_text('FIBO 内の結果 0件', timeout=15000)
        expect(page.locator('#resource-title')).to_have_text('リソースを選択')
        expect(page.locator('#resource-permalink')).to_be_hidden()
        expect(page.locator('#resource-properties dt')).to_have_count(0)
        scoped_params = parse_qs(urlsplit(page.url).query)
        assert scoped_params['q'] == ['foaf'] and scoped_params['namespace'] == params['namespace']
        assert 'id' not in scoped_params

        page.set_viewport_size({'width':360,'height':844})
        assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
        page.screenshot(path=args.output / 'mobile-scoped-empty.png', full_page=True)
        page.locator('#browse-search-all').press('Enter')
        expect(page.locator('#browse-scope-name')).to_have_text('公開グラフ全体')
        expect(page.locator('#browse-query')).to_have_value('foaf')
        expect(page.locator('#browse-query')).to_be_focused()
        expect(page.locator('#browse-search-all')).to_be_hidden()
        expect(page.locator('#resource-list').get_by_role('link', name='Friend of a Friend (FOAF) vocabulary')).to_be_visible(timeout=15000)
        assert parse_qs(urlsplit(page.url).query) == {'q': ['foaf']}
        page.set_viewport_size({'width':1400,'height':1000})

        page.goto(origin + '/', wait_until='networkidle')
        page.locator('#catalog-query').fill('BFO_0000001')
        page.locator('#catalog-query').press('Enter')
        expect(page.locator('#browse-query')).to_have_value('BFO_0000001')
        expect(page.locator('#resource-list a').first).to_have_text('entity')
        page.goto(origin + '/', wait_until='networkidle')
        page.locator('#vocabulary-filter').fill('zzzz-no-matching-vocabulary')
        expect(page.locator('#vocabulary-count')).to_have_text('一致するグループはありません。')
        expect(page.locator('#vocabulary-rows tr')).to_have_count(0)
        page.locator('#vocabulary-filter').clear()
        expect(page.locator('#vocabulary-more')).to_be_visible()
        page.locator('#vocabulary-more').click()
        assert page.locator('#vocabulary-rows tr').count() > 10
        snapshot = page.request.get(origin + '/web-api/v1/inventory').json()
        unnamed_namespace = 'https://example.org/fixture-vocabulary/0.1/'
        refreshed = {**snapshot, 'triples': snapshot['triples'] + 1, 'vocabularies': [
            {**group, 'label': 'New local vocabulary title'} if group['namespace'] == wot_namespace else group
            for group in snapshot['vocabularies']
        ]}
        refreshed['vocabularies'].append({'namespace': unnamed_namespace, 'classes': 0, 'properties': 1})
        page.route('**/web-api/v1/inventory*', lambda route: route.fulfill(json=refreshed))
        page.clock.fast_forward(61000)
        expect(page.locator('#catalog-triples')).to_have_text(f"{snapshot['triples'] + 1:,}")
        page.locator('#vocabulary-filter').fill('fixture-vocabulary 0.1')
        unnamed = vocabularies.get_by_role('link', name='fixture-vocabulary 0.1', exact=True)
        expect(unnamed).to_be_visible()
        assert parse_qs(urlsplit(unnamed.get_attribute('href')).query)['namespace'] == [unnamed_namespace]
        page.locator('#vocabulary-filter').fill('New local vocabulary title')
        expect(vocabularies.get_by_role('link', name='New local vocabulary title', exact=True)).to_be_visible()
        page.unroute('**/web-api/v1/inventory*')
        page.route('**/web-api/v1/inventory*', lambda route: route.fulfill(status=503, json={'error': {'message': 'テスト用の取得失敗'}}))
        page.locator('#catalog-refresh').click()
        expect(page.locator('#catalog-status')).to_contain_text('前回の取得結果')
        page.unroute('**/web-api/v1/inventory*')
        page.locator('#catalog-refresh').click()
        expect(page.locator('#catalog-status')).to_contain_text('ライブ')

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
            for path in ['/', '/workbench/', '/explore/']:
                page.goto(origin + path, wait_until='networkidle')
                assert page.evaluate('document.documentElement.scrollWidth <= innerWidth'), (path,width)
                assert page.locator('header nav a[aria-current="page"]').get_attribute('href') == path
                if width == 390:
                    page.screenshot(path=args.output / ('mobile-' + (path.strip('/') or 'catalog') + '.png'),full_page=True)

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
        result={'browser':browser.version,'live_search_detail_pagination':'passed','live_vocabulary_titles_and_iri_fallback':'passed','dublin_core_names_and_links':'passed','scoped_foaf_to_full_graph':'passed','private_inference_conversion_download':'passed',
                'invalid_input_cancel_and_failure':'passed','local_file_requires_submit':'passed','mobile_widths':[360,390,768],
                'api_results_cached':False,'offline':'passed','page_errors':errors}
        browser.close()
    (args.output/'live-browser.json').write_text(json.dumps(result,ensure_ascii=False,indent=2)+'\n')
    print(json.dumps(result,ensure_ascii=False,indent=2))


if __name__=='__main__':
    main()
