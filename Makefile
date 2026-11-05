PYTHON ?= python3

.PHONY: check
check:
	$(PYTHON) -m py_compile scripts/export_web.py scripts/record_export.py tests/test_export_web.py
	node --check web/app.js
	node --check web/sw.js
	node --check export-assets/search.js
	$(PYTHON) -m unittest discover -s tests -v
