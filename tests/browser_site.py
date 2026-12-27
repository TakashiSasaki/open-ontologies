#!/usr/bin/env python3
"""Read-only acceptance for navigation, catalogue, freshness, clipboard and PWA.

Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
"""
import argparse
import copy
from datetime import datetime, timedelta, timezone
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import threading
from urllib.parse import urlsplit
from playwright.sync_api import expect, sync_playwright


def check_home_links(page):
    install = page.locator('#install-top')
    expect(install).to_be_in_viewport(ratio=1)
    expect(install).to_contain_text('インストール')
    assert install.bounding_box()['height'] >= 44
    assert page.locator('header .brand').evaluate(
        "brand => brand.getBoundingClientRect().right <= document.querySelector('#install-top').getBoundingClientRect().left")
    links = page.get_by_role('navigation', name='ソースコード')
    repo = 'https://github.com/TakashiSasaki/open-ontologies'
    for label, target in [('GitHub リポジトリ', repo), ('サイトのソース', repo + '/tree/site')]:
        link = links.get_by_role('link', name=label, exact=True)
        expect(link).to_be_visible()
        expect(link).to_have_attribute('href', target)


def check_install(page):
    """Exercise the fallback and one-shot prompt without installing on the test host."""
    top, footer = page.locator('#install-top'), page.locator('#install')
    help_dialog = page.get_by_role('dialog', name='アプリをインストール')
    page.evaluate('installPrompt = null')
    top.focus()
    top.press('Enter')
    expect(help_dialog).to_be_visible()
    for platform in ('iPhone', 'Android', 'パソコン'):
        expect(help_dialog).to_contain_text(platform)
    page.keyboard.press('Escape')
    expect(top).to_be_focused()

    assert page.evaluate("""() => {
      window.promptCalls = 0;
      const event = new Event('beforeinstallprompt', {cancelable: true});
      event.prompt = async () => { window.promptCalls++; };
      event.userChoice = Promise.resolve({outcome: 'dismissed'});
      window.dispatchEvent(event);
      return event.defaultPrevented;
    }""")
    top.click()
    assert page.evaluate('window.promptCalls') == 1
    expect(help_dialog).to_be_hidden()
    footer.click()
    expect(help_dialog).to_be_visible()
    assert page.evaluate('window.promptCalls') == 1
    page.locator('#close-help').click()
    page.evaluate("window.dispatchEvent(new Event('appinstalled'))")
    for button in (top, footer):
        expect(button).to_be_disabled()
        expect(button).to_contain_text('追加済み')


def verify_upgrade(browser, previous, current, record, inventory):
    """Use a real prior worker/cache, then switch the loopback origin's files."""
    active = [previous.resolve()]

    class Handler(SimpleHTTPRequestHandler):
        def translate_path(self, path):
            relative = urlsplit(path).path.lstrip('/')
            candidate = (active[0] / relative).resolve()
            return str(candidate if candidate.is_relative_to(active[0]) else active[0] / '__missing__')

        def do_GET(self):
            path = urlsplit(self.path).path
            if path in ('/service.json', '/web-api/v1/inventory'):
                body = json.dumps(record if path == '/service.json' else inventory).encode()
                self.send_response(200)
                self.send_header('Content-Type', 'application/json')
                self.send_header('Content-Length', str(len(body)))
                self.send_header('Cache-Control', 'no-store')
                self.end_headers()
                self.wfile.write(body)
            else:
                super().do_GET()

        def end_headers(self):
            self.send_header('Cache-Control', 'no-store')
            super().end_headers()

        def log_message(self, *_):
            pass

    server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    context = browser.new_context()
    try:
        page = context.new_page()
        origin = 'http://127.0.0.1:' + str(server.server_port)
        page.goto(origin, wait_until='networkidle')
        page.evaluate('navigator.serviceWorker.ready.then(() => true)')
        page.evaluate('''() => new Promise(resolve => {
          if (navigator.serviceWorker.controller) resolve(true);
          else navigator.serviceWorker.addEventListener('controllerchange', () => resolve(true), {once:true});
        })''')
        old_cache = page.evaluate('caches.keys()')
        assert old_cache
        page.reload(wait_until='networkidle')
        active[0] = current.resolve()
        # A pre-existing cache-first worker controls this first new navigation.
        page.reload(wait_until='networkidle')
        check_home_links(page)
        expect(page.get_by_role('link', name='データ契約', exact=True)).to_be_visible()
        expect(page.locator('#catalog-status')).to_contain_text('ライブ')
        expect(page.locator('#vocabulary-rows tr').first).to_be_visible()
        assert page.locator('script[src*="?v="]').count() == 2
        assert page.evaluate('getComputedStyle(document.querySelector(".catalog-metrics")).display') == 'grid'
        # Await the asynchronous cache/registration checks themselves. An async
        # predicate passed to wait_for_function may be a truthy Promise before
        # its boolean result is resolved by the polling implementation.
        page.evaluate("""async (oldKeys) => {
          for (let attempt=0; attempt<150; attempt++) {
            const keys=await caches.keys();
            const registration=await navigator.serviceWorker.getRegistration();
            const replaced=keys.some(k=>k.startsWith('open-ontologies-landing-') && !oldKeys.includes(k)) && oldKeys.every(k=>!keys.includes(k));
            if(replaced && registration?.active?.state === 'activated' && navigator.serviceWorker.controller === registration.active && await caches.match('/workbench/') && await caches.match('/contracts/')) return true;
            await new Promise(resolve=>setTimeout(resolve,100));
          }
          throw new Error('New worker did not activate and cache the added page');
        }""", old_cache)
        context.set_offline(True)
        page.goto(origin + '/', wait_until='load')
        check_home_links(page)
        check_install(page)
        page.goto(origin + '/workbench/', wait_until='load')
        expect(page.locator('#workbench-form')).to_be_visible()
        context.set_offline(False)
    finally:
        context.close()
        server.shutdown()
        server.server_close()
        thread.join(timeout=2)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--url', required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--browser', type=Path)
    parser.add_argument('--previous-web', type=Path, help='Prior public shell for a real worker upgrade probe')
    parser.add_argument('--current-web', type=Path, help='New public shell for the upgrade probe')
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    origin = args.url.rstrip('/')
    errors, requests = [], []
    with sync_playwright() as p:
        browser = p.chromium.launch(headless=True, executable_path=str(args.browser) if args.browser else None)
        context = browser.new_context(viewport={'width': 1400, 'height': 1000},
                                      permissions=['clipboard-read', 'clipboard-write'])
        context.on('request', lambda req: requests.append(req.url))
        page = context.new_page()
        page.on('pageerror', lambda error: errors.append(str(error)))
        # Network errors are expected in explicit offline/error probes below;
        # application exceptions are never ignored.
        assert page.goto(origin, wait_until='networkidle').status == 200
        record = page.request.get(origin + '/service.json').json()
        inventory = page.request.get(origin + '/web-api/v1/inventory').json()
        assert record['check'] == 'ok'
        check_home_links(page)
        expect(page.locator('#catalog-status')).to_contain_text('ライブ')
        expect(page.get_by_role('link', name='データ契約', exact=True)).to_be_visible()
        page.screenshot(path=args.output / 'desktop-home.png', full_page=True)
        check_install(page)
        page.goto(origin + '/status/', wait_until='networkidle')
        expect(page.locator('[data-check]')).to_contain_text('正常')
        expect(page.locator('[data-field="metrics.tools"]')).to_have_text(str(record['metrics']['tools']))
        page.goto(origin + '/guide/#connect', wait_until='networkidle')
        page.locator('#copy').click()
        assert page.evaluate('navigator.clipboard.readText()') == 'https://open-ontologies.moukaeritai.work/mcp/core'
        page.locator('#profile-select').select_option('full')
        page.locator('#copy').click()
        assert page.evaluate('navigator.clipboard.readText()') == 'https://open-ontologies.moukaeritai.work/mcp'
        page.evaluate('installPrompt = null')
        page.locator('#install').click()
        expect(page.locator('#install-help')).to_be_visible()
        page.locator('#close-help').click()

        page.goto(origin + '/tools/', wait_until='networkidle')
        expect(page.locator('.tool-card')).to_have_count(record['profiles']['core']['tools'])
        page.locator('#tool-search').fill('onto_version')
        expect(page.locator('#tool-empty')).to_be_visible()
        page.locator('#tool-expand').click()
        expect(page.locator('.tool-card')).to_have_count(1)
        expect(page.locator('.tool-card')).to_contain_text('スナップショット')
        expect(page.locator('.tool-card .tag')).to_contain_text('変更の可能性')
        share_url = page.url
        page.reload(wait_until='networkidle')
        expect(page.locator('#tool-search')).to_have_value('onto_version')
        assert page.url == share_url
        page.locator('#tool-search').fill('')
        page.locator('#tool-access').select_option('read')
        expect(page.locator('.tool-card')).to_have_count(record['metrics']['read_only'])
        page.locator('#tool-search').fill('onto_status')
        expect(page.locator('.tool-card')).to_have_count(1)
        page.locator('#tool-search').fill('<script>alert(1)</script>')
        expect(page.locator('.tool-card')).to_have_count(0)
        assert page.locator('#tool-list script').count() == 0
        page.goto(origin + '/tools/#onto_version', wait_until='networkidle')
        expect(page.locator('#onto_version')).to_be_visible()
        page.goto(origin + '/tools/', wait_until='networkidle')
        page.screenshot(path=args.output / 'desktop-tools.png', full_page=True)

        for path in ['/guide/', '/status/', '/updates/']:
            response = page.goto(origin + path, wait_until='networkidle')
            assert response.status == 200
            assert page.locator('header nav a[aria-current="page"]').get_attribute('href') == path
            page.screenshot(path=args.output / ('desktop-' + path.strip('/') + '.png'), full_page=True)
        for width in [360, 390, 768]:
            page.set_viewport_size({'width': width, 'height': 844})
            for path in ['/', '/guide/', '/tools/', '/status/', '/updates/']:
                page.goto(origin + path, wait_until='networkidle')
                assert page.evaluate('document.documentElement.scrollWidth <= innerWidth'), (path, width)
                assert all(link.is_visible() for link in page.locator('header nav a').all())
                if width == 390:
                    page.screenshot(path=args.output / ('mobile-' + (path.strip('/') or 'home') + '.png'), full_page=True)
                if path == '/':
                    check_home_links(page)

        # Fault injection is browser-side only; it never changes the public record.
        stale = copy.deepcopy(record)
        stale['last_success_at'] = (datetime.now(timezone.utc) - timedelta(hours=1)).isoformat()
        page.route('**/service.json', lambda route: route.fulfill(json=stale))
        page.goto(origin + '/status/', wait_until='networkidle')
        expect(page.locator('[data-check]')).to_contain_text('最新の状態は未確認')
        page.unroute('**/service.json')
        failed = copy.deepcopy(record)
        failed['check'] = 'failed'
        page.route('**/service.json', lambda route: route.fulfill(json=failed))
        page.reload(wait_until='networkidle')
        expect(page.locator('[data-check]')).to_contain_text('最新の状態は未確認')
        page.unroute('**/service.json')
        page.route('**/service.json', lambda route: route.fulfill(status=503, body='unavailable'))
        page.reload(wait_until='networkidle')
        expect(page.locator('[data-check]')).to_contain_text('取得できません')
        page.unroute('**/service.json')

        page.goto(origin + '/', wait_until='networkidle')
        assert page.evaluate('navigator.serviceWorker.ready.then(() => true)')
        page.evaluate('''() => new Promise(resolve => {
          if (navigator.serviceWorker.controller) resolve(true);
          else navigator.serviceWorker.addEventListener('controllerchange', () => resolve(true), {once:true});
        })''')
        cache_urls = page.evaluate('''async () => {
          const urls = [];
          for (const name of await caches.keys()) for (const req of await (await caches.open(name)).keys()) urls.push(req.url);
          return urls;
        }''')
        assert not any(urlsplit(u).path.startswith(('/web-api','/mcp','/api','/health','/ontologies/','/service.json')) for u in cache_urls)
        context.set_offline(True)
        for path in ['/', '/guide/', '/tools/?set=full&q=onto_version', '/status/', '/updates/']:
            page.goto(origin + path, wait_until='load')
            expect(page.locator('h1')).to_be_visible()
        page.goto(origin + '/status/', wait_until='load')
        expect(page.locator('[data-check]')).to_contain_text('取得できません')
        context.set_offline(False)
        assert not any(urlsplit(u).path.startswith(('/mcp','/api','/health')) for u in requests)
        assert not errors, errors
        result = {'browser': browser.version, 'navigation': 'passed', 'search_and_sharing': 'passed',
                  'readonly_filter': 'passed', 'clipboard_and_profiles': 'passed',
                  'install_help_and_simulated_prompt': 'passed',
                  'mobile_widths': [360,390,768], 'stale_failure_offline': 'passed', 'pwa': 'passed',
                  'live_api_called': True, 'private_data_cached': False,
                  'tools': record['metrics']['tools'], 'checked_at': record['checked_at'], 'page_errors': errors}
        if args.previous_web and args.current_web:
            verify_upgrade(browser, args.previous_web, args.current_web, record, inventory)
            result['prior_worker_upgrade'] = 'passed'
        browser.close()
    (args.output / 'site-browser.json').write_text(json.dumps(result, ensure_ascii=False, indent=2) + '\n')
    print(json.dumps(result, ensure_ascii=False, indent=2))


if __name__ == '__main__':
    main()
