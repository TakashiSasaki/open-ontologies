#!/usr/bin/env python3
"""Serve only the public website, validated export, and observation on loopback.

Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
"""
import argparse
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import unquote, urlsplit


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--web', type=Path, required=True)
    parser.add_argument('--export', dest='export_dir', type=Path, required=True)
    parser.add_argument('--status', type=Path, required=True)
    parser.add_argument('--port', type=int, default=18787)
    args = parser.parse_args()

    class Handler(SimpleHTTPRequestHandler):
        def translate_path(self, path):
            path = unquote(urlsplit(path).path)
            if path == '/service.json':
                return str(args.status.resolve())
            base, relative = ((args.export_dir, path[len('/ontologies/'):]) if path.startswith('/ontologies/')
                              else (args.web, path.lstrip('/')))
            base = base.resolve()
            resolved = (base / relative).resolve()
            if not resolved.is_relative_to(base):
                return str(base / '__not_found__')
            return str(resolved)

        def list_directory(self, path):
            self.send_error(404)
            return None

        def end_headers(self):
            self.send_header('Cache-Control', 'no-store')
            self.send_header('X-Content-Type-Options', 'nosniff')
            self.send_header('Content-Security-Policy', "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; worker-src 'self'; object-src 'none'; base-uri 'self'; frame-ancestors 'none'; form-action 'none'")
            super().end_headers()

    ThreadingHTTPServer(('127.0.0.1', args.port), Handler).serve_forever()


if __name__ == '__main__':
    main()
