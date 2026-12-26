"""Check public inventory, comparison, downloads and narrow layouts."""
import argparse
import csv
import io
import json
import struct
from urllib.parse import urlsplit
from playwright.sync_api import sync_playwright, expect


def download(page, selector):
    with page.expect_download() as pending:
        page.locator(selector).click()
    return pending.value.path().read_text(encoding="utf-8-sig")


def check(page, origin):
    page.goto(origin, wait_until="networkidle")
    manifest = page.request.get(origin + "/manifest.webmanifest").json()
    for icon in manifest["icons"]:
        png = page.request.get(origin + icon["src"]).body()
        assert png.startswith(b"\x89PNG\r\n\x1a\n")
        assert struct.unpack(">II", png[16:24]) == tuple(map(int, icon["sizes"].split("x")))
    for width in (320, 360, 390, 768, 1024, 1440):
        page.set_viewport_size({"width": width, "height": 850})
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth"), width
    data = json.loads(download(page, "#inventory-json"))
    groups = data["vocabularies"]
    expect(page.locator("#catalog-groups")).to_have_text(str(len(groups)))
    page.select_option("#rank-kind", "properties")
    top = max(groups, key=lambda g: g["properties"])
    expect(page.locator("#ranking a b").first).to_have_text(f"{top['properties']:,}")
    page.select_option("#facet", "both")
    page.select_option("#order", "classes")
    rows = list(csv.DictReader(io.StringIO(download(page, "#csv"))))
    assert [int(r["classes"]) for r in rows] == sorted(
        (g["classes"] for g in groups if g["classes"] and g["properties"]), reverse=True)
    page.select_option("#versions", "yes")
    rows = list(csv.DictReader(io.StringIO(download(page, "#ontology-csv"))))
    assert len(rows) == sum(bool(o.get("version_iris")) for o in data["ontologies"])
    assert all(r["version_iris"] for r in rows)
    data["triples"] -= 1
    removed = groups.pop()
    data["ontologies"][0]["version_iris"] = ["urn:test"]
    page.set_input_files("#baseline", {"name": "test.json", "mimeType": "application/json",
                                      "buffer": json.dumps(data).encode()})
    for text in ("トリプル +1", removed["namespace"], "版 IRI 変更"):
        expect(page.locator("#comparison")).to_contain_text(text)
    page.set_input_files("#baseline", {"name": "bad.json", "mimeType": "application/json",
                                      "buffer": b"{}"})
    expect(page.locator("#comparison")).to_contain_text("形式")
    page.select_option("#query-kind", "class")
    page.fill("#catalog-query", "Person")
    page.press("#catalog-query", "Enter")
    expect(page.locator("#browse-kind")).to_have_value("class")
    items = json.loads(download(page, "#results-json"))["items"]
    page.locator("#resource-list a").first.click()
    assert json.loads(download(page, "#detail-json"))["properties"]
    assert items[0]["id"] in page.locator("#resource-title").inner_text()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser")
    parser.add_argument("--url", required=True)
    args = parser.parse_args()
    with sync_playwright() as pw:
        browser = pw.chromium.launch(executable_path=args.browser)
        page = browser.new_page()
        errors = []
        page.on("pageerror", lambda error: errors.append(str(error)))
        page.on("request", lambda req: errors.append(req.method) if req.method != "GET" or
                urlsplit(req.url).path.startswith(("/mcp", "/health", "/api/")) else None)
        check(page, args.url.rstrip("/"))
        assert not errors, errors
        browser.close()
        print("Dashboard checks passed")
