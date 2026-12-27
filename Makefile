PYTHON ?= python3

.PHONY: check
check:
	$(PYTHON) -m py_compile scripts/publish_site.py tests/test_publish_site.py
	$(PYTHON) -m py_compile scripts/export_web.py scripts/record_export.py scripts/update_site_info.py tests/test_export_web.py tests/test_site_info.py tests/browser_export.py tests/browser_site.py tests/browser_live.py tests/browser_dashboard.py tests/browser_contracts.py tests/serve_preview.py
	node --check web/live.js
	node --check web/contracts.js
	node --check web/app.js
	node --check web/sw.js
	node --check export-assets/search.js
	$(PYTHON) -m unittest discover -s tests -v
